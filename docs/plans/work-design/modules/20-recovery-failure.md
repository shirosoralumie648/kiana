# 20 恢复、重试与失败诊断（Recovery & Failure）

> 定位：Work 模式下「出错之后」的运行时。它把崩溃、重启、升级、休眠、断网、审批悬空、工具结果不明、迟到回执这些常驻助手的常态，收敛成**可观察、可对账、可人工接管**的状态，而不是让模型「反思一下再试一次」。
>
> 本文是设计拍板，不是实现完成报告。文中 `已核实` 指本会话读取过源码或文档；`修正` 指调研核查推翻了原始口径；`未核实` 只出现在文末附录，不支撑任何决策。

## 职责与边界

### 负责

| 能力 | 本模块的具体职责 | 交付物 |
|---|---|---|
| 错误分类 | 把失败归入规格/编排/验证/工具/环境五类，再分可重试子类；给出结构化错误码 | `ErrorClass`、`FailureAttribution` |
| 轨迹级故障定位 | 在 Run 的事件时间线上定位「首个坏事件」，归因到角色（PM/Worker/Verifier/工具）与上下文版本 | `FailureLocator` + 证据定位符 |
| 带外部反馈的反思重试 | 重试必须先有新外部信号；反思只作为生成新方案的输入，不作为证据 | `RetryGate`、`ExternalSignal` |
| 崩溃/重启/断网后的状态恢复 | 唯一恢复引擎，固定顺序执行；不确定就转人工 | `RecoveryEngine`、`RecoveryReport` |
| checkpoint | 上下文 checkpoint 绑定 Work/Run/基线 entry/digest；文件 checkpoint 只恢复 agent 自己写的文件 | 绑定元数据 + 恢复策略 |
| 幂等副作用与补偿 | 效果类别注册表、两阶段执行事实、幂等键、可补偿动作 | `EffectRegistry`、`ExecutionFact` |
| 在途 Run 对账 | 启动时把账本、审批事实、轨迹对齐；终态化/续跑/转人工 | `WorkRecoveryReport` 扩展 |
| 重复/迟到结果去重 | 按 `run_seq`/`terminal_seq` 定序，只归档不覆盖 | `LateResultArchived` |
| replay 标记 | 标记「重放了什么、为什么、用的哪个 schema」；禁止决策级重放 | replay 标记 + `Unreplayable` |
| 人工协调入口 | 类型化 `RecoveryProposal`/`RecoveryDecision` 状态机 | 提案与决策协议 |
| 可见恢复诊断 | 启动报告、`/work status`、RPC 事件、ephemeral 附件 | `RecoveryReport` |

### 不负责（明确交出去）

| 事项 | 归属 | 本模块的边界 |
|---|---|---|
| Work 状态机、header、`run_seq`、revision、epoch | work-ledger（02） | 只读账本、只通过 CAS 接口请求状态变更；绝不直接改 header |
| 审批 TTL、收件箱、通知投递 | human-attention（04） | 只产生提案；不自动裁决、不绕过 TTL |
| PM 的重规划、换人、验收 | pm-orchestrator（05） | 只提供错误分类、剩余预算、升级建议；不代替 PM 决策 |
| 计划图节点状态 | plan-task-graph（06） | 只读图版本；不修改节点 |
| 子 Agent 委派策略 | worker-delegation（07） | 只对已有 Run 做对账；不创建委派 |
| Worker 的 step journal、return view | worker-runtime（08） | 消费其记录；不直接写 journal |
| 请求编译、作用域、checkpoint 注入 | context-compiler（12） | 只提供 recovery ephemeral 与绑定元数据；不拼请求 |
| 验收判定 | acceptance-gate | 只保证「结果未知不得被当成通过」；不判定通过 |
| 审计格式与保留 | audit-trace | 只发恢复事件；不定义审计记录 |
| 调度与准入 | work-scheduler | 恢复不是优先级通道；续跑仍走准入 |
| 权限裁决 | permission engine | 不重新裁决权限；审批与策略结果只读 |
| Prompt 工程 | 各 Agent profile | 不负责「让模型反思得更好」 |

### 三条边界（硬规则）

1. **恢复只追加事实，不改历史**：合成结果必须带 `synthesized:true` 与原因；不删除、不改写原始 JSONL；不把「不知道」写成「失败」。
2. **恢复不自动执行不可逆副作用**：效果类别为 `UnsafeToRetry` 的调用，一旦派发过且结果不明，只能人工对账；恢复不得替用户重发。
3. **恢复不是第二状态权威**：Work/Run 状态只由账本 CAS 写；恢复只提交 `RecoveryPlan` 与提案，由权威模块落状态。02 已明确禁止恢复直接改 header 或静默重放 journal，本模块接受该约束。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

> 归属说明：模块定义把本模块标为 `origin=user-extended`。但《Kiana_Work_设计想法总览》§4 明确把「后台迟到和重启恢复」「旧 Run 晚到只作历史」列在「历史规格与我建议的规则」，**不是用户直接引语**。本文按「产品要求」处理，但出处按原始文档如实标注，不冒充用户原话。

| # | 想法/需求 | 出处与归属 | 本模块落点 |
|---|---|---|---|
| U1 | 常驻助手运行数天，崩溃/升级/休眠/断网是常态；恢复必须是一等能力 | 模块定义（user-extended） | D1、D8 |
| U2 | 「后台迟到、重启恢复」必须可验证，不能只在文档里 | 总览 §4 工程建议（非用户原话）+ 对话记录 G3 | D3、D8、验证章 |
| U3 | 旧 Run 晚到只作历史保存，不覆盖当前状态 | 总览 §4 工程建议（非用户原话） | D3 |
| U4 | 提交不等于接受；旧证据不能给新版本盖章 | 总览 §4 工程建议 | D3、D5 |
| U5 | 失败也要保留可用结果，不能整单丢弃 | 总览 §3/§4 + 对话记录 W-05 | D2、D6（partial 语义） |
| U6 | 预算与权限受控，先单 PM 单 Worker | 总览 §4 工程建议 | D6 |
| U7 | 做「可见的恢复」，用户要知道发生了什么、要不要确认 | 总览 §3 Runtime 行（综合整理） | D5 |
| U8 | 恢复顺序若错（先修 dangling tool 再扫审批）会吞审批或伪造失败结果 | 模块定义 + `APPROVAL-AND-VERIFICATION.md` §2.3 | D1 |
| U9 | 只重试不引入外部反馈，会「反思后更自信地错」 | 模块定义（调研结论，非用户原话） | D6、D7 |
| U10 | 旧 Run 的结果不能覆盖新 Run 的验收；迟到结果应可审计 | 对话记录 2026-11-25 综合（U3/U4 的同义展开） | D3 |

**本模块调研新增（不是用户提出的）**：

- 类型化 `RecoveryProposal`/`RecoveryDecision` 状态机与 stale 处理（借鉴 open-swe）。
- 效果类别注册表 + 全工具两阶段执行事实（现有实现只覆盖审批门控的子 Agent 工具）。
- 以 `run_seq`/`terminal_seq`/`epoch` 作为唯一新旧判定，墙钟只做展示。
- 禁止决策级确定性重放；调试重放与恢复重放分离，并引入 `replay_schema_version`/`Unreplayable`。
- 崩溃签名、恢复预算、死信（crash-loop guard）。
- checkpoint 绑定 `run_id`/`base_entry_id`/`covered_digest`。
- 与 MAST/TRAIL 对齐的五类错误分类 + 确定性故障定位器。
- 故障注入矩阵：kill -9、ENOSPC、时钟跳变、双进程 lease 竞争。
- 恢复可见性指标与评测口径。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 做法 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| DBOS（durable workflows） | workflow ≈ Run，step ≈ 模型/工具调用；持久化 workflow 输入与 step 输出；恢复通过原子 dequeue 重新入队，只允许一个 runner，重复恢复幂等；超过恢复次数进死信 | 恢复是「重新入队」而不是「直接执行」；step 结果日志；重复恢复幂等；死信上界 | DBOS 假设 step 可重放、结果可序列化；Kiana 的工具副作用在进程外，审批在另一个存储 |
| Temporal | Activity 至少一次 + heartbeat/Start-To-Close；重试策略默认 initial 1s、系数 2.0、最大间隔 100×、默认不限次数；`nonRetryableErrorTypes` 显式排除 | 可重试/不可重试类型化；心跳识别「进程死了但 Activity 还挂着」；预算参数化 | Workflow 代码必须确定性；Kiana 的「编排器」是模型，不能照搬确定性重放 |
| Azure Durable Functions | orchestrator 代码必须确定性；时间、随机、IO 只能放 activity；升级要版本化 | 把不确定性隔离到 activity；replay 需要 schema/version | 模型本身就是编排器，无法保证确定性；只能做「向前续跑」 |
| Claude Code（本地参考实现） | `filterUnresolvedToolUses` 清理未闭合 tool_use；`interrupted_turn` → `interrupted_prompt`，注入 `isMeta` 的「Continue from where you left off.」，用 `NO_RESPONSE_REQUESTED` 哨兵；警告不要调 `normalizeMessages()` 重造 UUID，否则绕过 JSONL 去重 | 悬挂调用的检测与「续跑提示」；重放标记去重；不改写既有 id | 主要依赖 transcript 修补，不处理审批与账本的跨存储对账；不区分效果类别；不能直接判定「副作用是否发生」 |
| Gemini CLI | 每次工具调用前做 shadow-git checkpoint；`/restore` 重新提议原始 tool call，并要求用户确认 | checkpoint 与「重新提议而非偷偷重放」；恢复需确认 | 文件恢复不等于运行恢复；shadow git 只覆盖文件，不覆盖审批/网络/后台任务 |
| LangGraph | thread + checkpoint 持久化，按 namespace 隔离 | 以 thread/checkpoint 为恢复边界；namespace 隔离 | 图编排是确定的；Kiana 的决策不确定，不能把图恢复当成 agent 恢复 |
| Microsoft Agent Framework | checkpoint 绑定 response snapshot 到精确 checkpoint ID，恢复优先选择较早边界 | checkpoint ID 绑定，禁止「拿最新摘要套旧运行」 | 不覆盖跨存储（审批/账本/轨迹）的一致性 |
| open-swe | 类型化恢复提案：retry/defer/pause/escalate/except_tests；状态 pending/applying/applied/escalated/superseded；过期提案 superseded | 提案状态机；stale 不生效；人工协调是一等协议 | 动作集偏 coding；没有 Work/Run 账本与验收版本 |
| Stripe Idempotency-Key | key ≤255 字符、至少保留 24h；同 key 不同参数报错；GET/DELETE 不受影响；重放已存响应（含 500） | 幂等键语义；参数不同即冲突；结果可重放 | 只覆盖 HTTP API；任意本地副作用（shell、MCP、文件）没有统一的服务端去重 |
| Sagas | 用语义补偿代替回滚；允许中间态可见；补偿本身可能失败 | 补偿注册表；部分完成必须可见；补偿失败也要记录 | 不是原子回滚；Kiana 的 shell/网络动作多数不可补偿 |
| ARIES | redo-all-then-undo-losers，loser 的更新也要 redo，再写 CLR 撤销 | 「先恢复到一致点，再撤销失败者」的顺序；CLR 类似补偿日志 | 数据库页级模型，不适用于外部工具副作用 |
| TxFlash | 约 95% 事务是单页；BPCC 每页 28 字节元数据 | 小元数据、批量提交、低开销日志 | 只解决存储层原子性，不解决跨存储与外部副作用 |
| Kafka exactly-once（2017） | exactly-once 只在 Kafka 内部成立 | 「边界内 exactly-once、边界外至少一次 + 幂等」的诚实口径 | 不能外推到任意工具调用 |
| AutoGPT crash 测试 | 在第 N 次写后 `os._exit(9)`，断言无残留 | kill-at-Nth-write 的确定性注入；退出码 9 模拟硬崩 | 只覆盖单进程文件写，不覆盖审批/租约 |
| CrashMonkey | 黑盒有界崩溃测试，328 个 workload 约 12 分钟；UT Systems and Storage Lab | 有界 workload + 可重复的崩溃点枚举 | 面向文件系统；Kiana 要扩到账本/审批/后台任务 |
| FoundationDB | 单线程确定性模拟、虚拟时钟、故障注入、夜间长跑 | 虚拟时钟 + 故障注入 + 确定性调度 | 只适用于可模拟组件；真实模型/网络只能有限模拟 |
| Goose | 用外部成功检查（success checks）判定，而不是模型自报；kickoff 带 attempts | 外部信号作为重试/成功的前提 | 没有 Work 账本与多 Agent 对账 |
| A2A | 终态任务不可变；SubscribeToTask 订阅后续；jti/timestamp 去重 | 终态不可变；迟到事件只订阅不改写；消息去重 | 协议层约束，不提供本地恢复顺序 |

> 未纳入对比：ChatGPT Work / Grok / dot 的恢复机制没有可核实的机制文档，只有界面观察（附录 U1），不作为依据。

## 研究证据（支持 / 反面，分开列）

### 支持

| # | 证据 | 关键数字/结论 | 对本模块的含义 |
|---|---|---|---|
| S1 | MAST（arXiv:2503.13657）[24] | 3 大类、14 种失败模式；v3 中 step repetition 15.7%、reasoning-action mismatch 13.2%、unaware termination 12.4%、disobey spec 11.8%；前三种合计 41.3% | 错误分类要覆盖「重复步骤/说做不一致/不知道何时停/不守规格」；重试必须能识别「同动作同参数」 |
| S2 | TRAIL [25] | 148 条轨迹；最好的模型联合定位准确率约 11% | 轨迹级故障定位不能交给模型自评；确定性事件定位必须是权威 |
| S3 | Who&When [26] | agent 级 53.5%、step 级 14.2%；并非首个系统研究（已修正） | 角色级归因比步级容易；步级定位要结构化事实支撑 |
| S4 | Valmeekam 等 self-critique 研究 [27] | 自评 55% vs 仅生成 40% vs 外部可靠验证器 88%；不能引用「自评更差」的旧口径 | 反思不是没用，但**只有外部信号**才接近可靠；重试门控必须要求新信号 |
| S5 | τ-bench [28] | retail pass^1 61.2%，pass^8 <25% | 同一策略反复重试不能带来可靠性；必须换策略/换人/加验证 |
| S6 | Thinking Machines「Defeating Nondeterminism in LLM Inference」[29] | temperature 0 仍有 80/1000 不同输出；分歧出现在第 103 个 token；batch-invariant kernel 可消除采样非确定性但不能消除外部状态 | 决策级确定性重放不可行；恢复只能向前续跑 |
| S7 | Google SRE [30] | 每请求 ≤3 次尝试；重试流量占比 <10%；只在失败层的上一层重试；最坏约 3×、典型 1.1× | 重试预算与单层重试的硬约束 |
| S8 | AWS Builders' Library [31] | 5 层各重试 3 次 = 243× | 禁止多层叠加重试；恢复引擎不得再加重试 |
| S9 | DBOS 文档/论文 [21] | 恢复通过原子 dequeue 重新入队，只有一个 runner；重复恢复幂等；超过 max recovery attempts 进死信 | 恢复动作必须幂等；崩溃循环要有上界 |
| S10 | 崩溃测试实践 [38][39][40] | AutoGPT kill-at-Nth-write；CrashMonkey 有界 workload；FoundationDB 确定性模拟 + 虚拟时钟 | 恢复正确性必须用注入故障验证，不能只靠单元测试 |
| S11 | 提案协议实践 [44][45] | open-swe 的过期提案 superseded；A2A 终态任务不可变 | 人工协调要 typed、可过期、不可覆盖终态 |
| S12 | Kiana 既有实现 [10][17] | replay intent/dispatched 标记、审批执行 dispatch/result/outcome_unknown 已存在，并有测试 | 不需要从零造轮子；本模块主要是补顺序、补效果类别、补可见性 |

### 反面

| # | 反面证据 | 结论 | 应对 |
|---|---|---|---|
| C1 | Durable Functions 的确定性约束 [23] + LLM 采样非确定性 [29] | 任何「重放决策得到同一结果」的设计都是错的 | D4：恢复向前续跑；调试重放只读、录制输出、带 schema 版本 |
| C2 | Kafka 边界内 exactly-once [36] + Tyler Treat 2015-03-25 [37] + Stripe 幂等键 [32] | 端到端 exactly-once 不可能；只能「至少一次 + 幂等/去重」 | D2：幂等键 + 两阶段事实 + 不确定转人工；不宣称 exactly-once |
| C3 | Gemini CLI shadow git [41] | checkpoint 恢复可能覆盖用户改动 | D8：只恢复 agent 写过的文件；内容哈希不匹配就跳过；需用户确认 |
| C4 | AWS 多层重试放大 [31] + SRE 重试预算 [30] | 恢复 + 重试叠加会放大故障 | D6：单层重试；恢复不自动重试不可逆动作；全局预算 |
| C5 | 元数据与 fsync 成本（TxFlash [35]、ARIES [34]） | 恢复状态不能无限膨胀；每步强制 fsync 会拖慢 | D2/D10：小元数据、批量提交、只对不可逆动作强制 durable |
| C6 | MAST/TRAIL 是观察性标注 [24][25] | 标签不是因果；模型分类器不可靠 | D7：确定性定位器为权威，模型只给假设 |
| C7 | CrashMonkey 仍能发现新文件系统 bug [39] | 崩溃一致性测试永远不完整 | D8：矩阵是发布门禁；矩阵外标 unknown，不宣称正确 |
| C8 | 提案疲劳/通知疲劳（04 模块的收件箱风险） | 过多人工确认会被忽略 | D5：只对不确定项提案；安全动作自动做；批量呈现 |
| C9 | 三源不一致收敛没有直接研究（附录 U2） | 这是设计判断，不是实验结论 | D1：冲突一律 fail-closed 转人工；用故障矩阵验证 |

### 证据如何影响设计（一句话）

支持证据把「重试」从循环变成门控（S4/S5/S7），把「定位」从模型自评变成确定性事件（S1/S2/S3/C6），把「恢复」从重放变成向前续跑（C1）；反面证据把「幂等」限定在可证明的边界内（C2），把「checkpoint」限定在可证明的文件集内（C3），把「三源对账」逼成 fail-closed（C9）。

## 设计决策（D1, D2...）

### D1 恢复只有一个引擎，权威顺序固定为「审批事实 → Run 对账 → 悬挂调用修复 → 上下文重建」

**决策**

1. 启动、重连、`/work resume` 都只调用一个 `RecoveryEngine::run(trigger)`。内部四个阶段**串行、不可换序、不可并发**：
   - **Phase A 审批事实**：折叠 `request/decision/execution`，得到每个审批的权威视图；只读，不写轨迹。
   - **Phase B Run 对账**：读 Work 账本、`run_seq`、`revision`、`owner_epoch`、lease 与后台 journal；判定每个 Work/Run 是活的、终态的、可续跑的、还是需要人工对账；不写轨迹。
   - **Phase C 悬挂调用修复**：只对「不被审批事实拥有」的悬挂 tool call 合成结果；审批拥有的调用按 A 的视图处理（pending → 保持；denied/expired → 合成 `denied`/`expired` 结果，语义是「未执行」而不是「执行失败」；approved+dispatched+无 result → `outcome_unknown`，不是 failed）。
   - **Phase D 上下文重建**：选择 checkpoint、构造 recovery ephemeral、计算 scope；只读投影，不写新 checkpoint，直到 A–C 落定。
2. 三源分工固定：**审批事实**回答「允许吗/批了吗/派发了吗/有结果吗」；**Work 账本**回答「谁拥有、是否活着、是否终态、顺序与版本」；**transcript** 回答「模型看到了什么」；副作用是否发生由 execution facts 回答，transcript 在无 execution fact 时只是弱证据。
3. 同一问题两源冲突时，不选边：`NeedsManualReconciliation` + 冻结该 Work 的新写入 + 生成提案；报告里列出冲突的两条证据。
4. 不假设跨存储事务。全部采用「append-only 事实 + 幂等折叠 + 启动对账」，与 `APPROVAL-AND-VERIFICATION.md` §2.3 的既有裁决一致。
5. 顺序的强制实现：`plan_recovery` 的入参必须含 `RecoveryFacts`（审批/执行/账本视图），不再提供「只给 transcript」的入口；旧的 `plan_manager_recovery(&SessionManager)` 降为内部测试辅助，生产路径禁止调用。
6. 「已批准未派发」（`approved-pending-execution`，无 dispatch 事实）的处理固定如下，不留二义：
   - TTL 未过期 + 原 Run 非终态 + 绑定重校验（argsDigest/resourceScope/policyVersion/profileHash/permission_mode）通过 → **同一 Run 执行且只执行一次**；
   - TTL 已过期 → 派生 `Expired`，**不执行**；
   - 原 Run 已终态、无法续跑（session/profile 不匹配）或绑定重校验失败 → **不执行**，生成 `Resume` 或 `Escalate` 提案，说明原因。

**理由**

- Phase A 回答「授权」，必须最先；若先修悬挂调用，一个实际在等审批的 tool call 会被合成成「执行失败」，审批被吞，且 append-only 的假事实无法撤回（U8）。
- Phase B 回答「该不该由我处理」；不先做 lease/epoch/终态判定，恢复可能替另一个进程写、或在终态 Run 上补写，制造重复终态。
- Phase C 会写事实，必须在 A/B 之后；Phase D 只读，必须最后，否则摘要会把悬挂调用盖掉，后续再也看不见。
- 三源三分法避免「transcript 缺失 = 未执行」这一经典错误；execution fact 的 dispatch 记录才是「可能已发生」的证据。

**依据**

[2]（§2.3 顺序与跨存储规则）、[6]（现有纯分类器）、[7]（`recover_work` 已在内部先折叠审批）、[8]（ExecutionFacts）、[9]（账本终态与 lease）、[15]（当前顺序倒置的位置）、[21]（恢复=重新入队而非直接执行）、[44]（过期提案不生效）。

**反面证据与应对**

- 反面：固定四阶段会增加启动延迟，大 transcript 上 Phase C/D 可能很慢（C7）。应对：A/B 只读结构化事实；C 只处理尾部与异常项；D 延迟到首次请求前；总恢复预算默认 30s，超时输出 partial 报告并保持 Work 非终态，允许 `/work recovery continue`。
- 反面：审批事实与账本可能同时缺失（用户删文件、磁盘损坏），无法对账。应对：`RecoveryInputIncomplete`，只读诊断，禁止创建新 Run，不猜。
- 反面：冲突全部转人工会造成提案疲劳（C8）。应对：只对「可能已发生副作用」和「终态冲突」转人工；纯读修复、审批过期终态化、后台通知补发属于安全动作，自动做并报告。

**被否决的备选**

- 先修 dangling 再扫审批：会伪造失败、吞审批（U8）。
- 把 transcript 当唯一权威：结果缺失 ≠ 未执行。
- 先自动跑起来再对账：可能在别人的 Run 上写。
- 三源 last-write-wins：掩盖冲突，违反「提交不等于接受」。

### D2 副作用按效果类别分级；派发前写 dispatch，结果不确定写 `outcome_unknown`；只有可证明安全的才自动重试

**决策**

1. 效果类别固定四类，另加 `Unknown`：

| 类别 | 判定 | 崩溃/失败后的动作 | 例子 |
|---|---|---|---|
| `PureRead` | 无持久副作用、可重复 | 可自由重试 | read/grep/glob/list、只读查询 |
| `IdempotentWrite` | 有写但可用前置条件/内容哈希证明幂等 | 带幂等键重试；前置条件失败则确定性失败 | 整文件 write（带 expected pre-hash）、带 `If-Match` 的更新 |
| `Compensable` | 有写但可用语义补偿撤销 | 先记录补偿意图，再恢复；补偿失败要可见 | 受 AgentWriteLedger 跟踪的文件编辑、可回滚的 git worktree |
| `UnsafeToRetry` | 外部副作用不可证明幂等、不可补偿 | 派发过且结果不明 → `outcome_unknown`，绝不自动重试 | shell、网络、邮件、MCP 未知工具 |
| `Unknown` | 无法分类 | 按 `UnsafeToRetry` 处理（fail-closed） | 未注册的 MCP/扩展工具 |

2. 注册表来源：内置工具硬编码；shell 按只读命令白名单与权限分析；MCP 的 `readOnlyHint`/`idempotentHint` 只作**提示**，不作授权（外部服务器不可信）；扩展工具必须显式注册，否则 `Unknown`。
3. 两阶段执行事实（对所有 `UnsafeToRetry`/`Compensable` 工具，不再只限审批门控的子 Agent 工具）：
   - `dispatch` 必须在副作用发生前 durable 写入；写失败则不执行（fail-closed）。
   - `result` 在执行后写；写失败**不得**把已产生的结果改成失败，只留诊断，重启对账会看到 dispatch-without-result。
   - `result.status` 必须是 `succeeded | failed | unknown`；网络错误、超时、进程丢失默认 `unknown`，不是 `failed`。
   - `result` 记录 `outputDigest` 与 `resultRef`（有界引用/证据存储定位），不内联大输出；这样轨迹丢失时可在人工确认后重建，而不是只能猜。
4. 幂等键：`(work_uid, work_id, run_id, tool_call_id, args_digest)`；审批再加 `approval_id`，后台任务用 `(task_id, terminal_seq)`。同键同参数折叠；同键不同参数 → 冲突，转人工。
5. 「已发生未确认」的完整标记链：
   - 执行事实 `outcome_unknown { reason: process_lost_after_dispatch | network_partition | result_write_failed }`；
   - Work 状态 `NeedsManualReconciliation`；
   - 给模型的合成工具结果 `outcomeUnknown:true` + `effectClass` + 「不要重试，向用户报告」；
   - 验收侧看到 unknown 不得判通过；
   - 提案：`MarkExecuted` / `MarkNotExecutedAndRetry` / `Abandon` / `RestoreWorkspace`。
6. 补偿只对 `Compensable` 生效；补偿是**语义补偿**不是回滚，补偿失败也要记录为 `CompensationFailed` 并可见；`UnsafeToRetry` 没有补偿，只能可见部分完成 + 人工。

**理由**

- 现有两阶段事实只挂在审批门控的子 Agent 工具路径上（[17]）；本会话未看到父会话工具走同一协议，结果事实也只记 status、不记输出引用（[17]），轨迹丢了就无法重建。把两阶段事实推广到所有不可逆工具，才能回答「副作用是否发生」。
- 合成结果若把 unknown 写成 failed，会诱导模型重试，直接制造重复副作用；这是本模块最危险的错误。
- MCP 注解不可信，未知默认 unsafe，符合安全边界。

**依据**

[2]（§2.4 绑定与两阶段）、[8]（执行事实）、[17]（现有 dispatch/result 与写失败诊断）、[32]（幂等键）、[33]（Sagas）、[34]（ARIES 先 redo 后 undo）、[36][37]（exactly-once 边界）、[5]（T8/T11/T16）。

**反面证据与应对**

- 反面：效果分类可能错（工具自称只读却写盘），MCP 注解不可信。应对：未知 fail-closed；只读白名单由权限分析生成；分类错误按安全事件审计，可回退到 `UnsafeToRetry`。
- 反面：两阶段写增加延迟与磁盘（C5）。应对：只对 `UnsafeToRetry`/`Compensable` 强制 durable；`PureRead` 不记；批量 fsync；结果引用不内联大输出。
- 反面：dispatch 写入后进程崩溃，仍无法确定副作用是否发生。应对：这正是 `outcome_unknown` 的定义；不假装能确定，转人工。
- 反面：幂等键无法阻止「外部系统已执行但本地没记录」。应对：接受至少一次语义；外部系统自己的幂等键（如 Stripe）能覆盖的部分才声明强幂等。

**被否决的备选**

- 所有工具自动重试：重复副作用。
- 只靠 transcript 判断是否执行：缺失 ≠ 未执行。
- 把 MCP `readOnlyHint` 当授权：服务器可撒谎。
- 用「重放整个 Run」替代幂等：C1/C2 直接否定。
- 只在内存里记录执行事实：崩溃即丢，等于没有。

### D3 迟到/重复结果只归档；新旧由 `run_seq`/`terminal_seq`/`epoch` 判定，墙钟不参与

**决策**

1. 唯一顺序字段：Run 级 `run_seq`（单调，由 02 持久化）、终态 `terminal_seq`、写入 CAS 的 `revision`、所有权 `owner_epoch`。`attempt` 只作展示；`finished_at_ms`/`created_at_ms` 只作展示，**任何比较都不得使用墙钟**。
2. 判定规则：

| 问题 | 字段 | 规则 |
|---|---|---|
| 哪个 Run 是当前 | `run_seq` | 非终态优先；否则取最大 `run_seq` 的终态 Run |
| 是否同一个 Run | `run_id` | 字符串相等；不允许按时间/内容猜 |
| 重复终态 | `(run_id, terminal_seq)` | 同键只落一次；重复回执幂等折叠 |
| 迟到回执 | `run_seq` 小于当前 | 归档，不改 header/tip/验收 |
| 旧进程写入 | `owner_epoch` | 小于当前 epoch 的写入拒绝并审计 |
| 并发写冲突 | `revision` | CAS 失败即重读，不覆盖 |

3. 迟到/重复结果的处理是 `LateResultArchived { work_uid, work_id, run_id, run_seq, terminal, archived_at_ms, reason: stale_run | duplicate_terminal | stale_epoch, evidence_ref }`：只追加历史，不改变当前 Run、不改变 Work header、不改变验收结论；在 `/work status` 与审计里可见。
4. 若迟到结果包含「当前已验收产物可能是错的」的证据，只能生成 `RecoveryProposal::ReviewLateResult`，由验收模块（acceptance-gate）决定是否重新验收；恢复不直接撤销 Accepted。
5. 后台任务的重复通知按 `(task_id, terminal_seq)` 去重，投递语义至少一次，展示一次；`work_backed` 的后台任务不参与通用 sweep，账本权威。
6. 旧数据迁移：没有 `run_seq` 的历史 Run 由 02 的迁移补号；迁移前按 `(run_id, finished_at_ms, terminal_seq)` 只做一次性排序并标记 `legacy_order=true`，迁移后不得再用该排序。

**理由**

- 墙钟会被 NTP、休眠、手动改时间破坏；休眠唤醒后 `finished_at` 可能倒退。用墙钟判新旧会把迟到结果误判成最新，覆盖当前验收（U3/U4）。
- 02 已决定用 `run_seq` 取代 `finished_at_ms` 选 tip，并规定非当前 Run 完成时 `LateResultArchived`；本模块必须与之一致，不能自造第二套顺序。
- 终态不可变（A2A）与「提交不等于接受」要求迟到结果只能作为历史/证据，不能直接改结论。

**依据**

[1]（§4 tip_run、§7 R-11）、[9]（`tip_run` 现状 :1075-1090、`WorkRecoveryReport`）、[11]（后台 `terminal_seq`/`attempts`）、[45]（终态不可变）、[18]（旧 Run 晚到只作历史）、[16]（E2E-E 未验证）。

**反面证据与应对**

- 反面：归档可能掩盖重要证据。应对：归档可见、可检索、可生成 `ReviewLateResult` 提案；不删除。
- 反面：`run_seq` 迁移前存在乱序。应对：一次性迁移 + `legacy_order` 标记；迁移后禁止旧排序；迁移脚本有回滚。
- 反面：用户可能期望「最新完成的就是最新状态」。应对：UI 明确显示 `run_seq` 与「已归档」标识；文案不承诺时间顺序。

**被否决的备选**

- 以 `finished_at_ms` 最大者为最新：休眠/时钟跳变下错误。
- 迟到结果直接覆盖当前 Run：违反 U3/U4，且无法撤回。
- 删除迟到结果：丢失证据，审计不可用。
- 用 `attempt` 判新旧：attempt 只是展示计数，不保证单调。

### D4 恢复向前续跑；不做决策级确定性重放

**决策**

1. 恢复模式只有四种：
   - `ResumeForward`（默认）：在账本上追加新 Run（02 的 `retried_from`；当前代码字段名 `resumed_from`，语义相同，待 02 统一），从最后提交的 step/return view 继续；不重放模型决策，不重放工具执行。
   - `RebuildContext`：同一 Work 内重建上下文（checkpoint/轨迹），不产生新 Run，不重放。
   - `RestoreWorkspace`：显式恢复文件 checkpoint，需用户确认；恢复后 Run 仍按「已中断」处理，不自动重跑工具。
   - `ReplayUserPrompt`：仅用于 `InterruptedPrompt`，把用户最后一条消息作为一次新的 model turn 重放；必须写 intent + dispatched 标记，只允许一次；`InterruptedTurn` 永不走此模式。
2. 禁止 `ReplayDecision` 与 `ReplayExecution`：恢复不得重新请求模型以「重现」当时决策，也不得重新执行已派发的工具。
3. 调试重放（离线、只读、不产生副作用）允许：只消费录制的事件与输出，带 `replay_schema_version`；缺少任一必需事件 → `Unreplayable`，不得用模型补写。
4. 标记：沿用 `kiana.recovery-replay-intent`（计划）与 `kiana.recovery-replay`（已派发），新增 `mode`、`entryId`、`runId`、`replaySchemaVersion`；新增 `kiana.recovery.unreplayable`。同一 `entry_id` 只重放一次；重放标记先写 intent 再写 dispatched，写失败则不重放。
5. 非确定性来源必须在恢复报告里声明：模型采样、时间/随机、外部世界状态、工具/二进制版本、文件系统状态。报告不声称「恢复后与崩溃前等价」，只声称「从最后持久点继续，且副作用不重复」。

**理由**

- LLM 在 temperature 0 下仍非确定（80/1000，分歧 token 103），Durable Functions 也要求 orchestrator 确定性；模型就是编排器，决策级重放不可能等价（C1）。
- 恢复目标不是「复现过去」，而是「不重复副作用、不丢已完成工作、让用户知道差异」。
- 现有代码已经区分 `InterruptedPrompt`/`InterruptedTurn`，且 `SyntheticToolResults` 返回 `Ok(false)`（不重放），本决策是对既有行为的正式化。

**依据**

[29]（采样非确定性）、[23]（确定性编排约束）、[10]（replay 标记与 `SyntheticToolResults`）、[3]（§7 重启语义）、[41]（重新提议而非偷跑）。

**反面证据与应对**

- 反面：不能重放会降低可调试性。应对：调试重放是独立只读通道；录制足够事件；`Unreplayable` 明确标出。
- 反面：向前续跑可能错过「当时为什么这么做」的上下文。应对：return view + 决策记录 + 失败证据随 Run 携带；不靠重放脑补。
- 反面：`ReplayUserPrompt` 可能重复用户意图。应对：只对 `InterruptedPrompt`、只一次、有标记、可见。

**被否决的备选**

- 用确定性重放作为恢复主路径：C1 否定。
- 重放模型请求「对齐」当时输出：浪费且不可能一致。
- 重放工具执行：重复副作用。
- 用模型补写缺失事件：伪造证据。

### D5 人工协调是类型化协议；恢复必须可见

**决策**

1. `RecoveryProposal` 的动作集固定：`Resume`、`RetryStep`、`MarkExecuted`、`MarkNotExecutedAndRetry`、`Abandon`、`RestoreWorkspace`、`ReviewLateResult`、`Defer`、`Escalate`。
2. 状态机：`Pending → Applied | Rejected | Superseded | Escalated | Expired`；`Applied` 是终态，不可重复应用。绑定 `(proposal_id, work_uid, run_id, run_seq, terminal_seq, epoch, plan_hash)`；任一绑定字段变化 → `Superseded`，旧提案不生效。决策 append-only，同一提案的第一个有效决策生效，重复决策幂等忽略并审计。
3. 谁可应用：用户；宿主策略只能在用户预先授权的范围内代为应用（例如用户已显式开启「自动继续只读修复」），且必须记录授权来源。系统**永不**自批准。安全动作（审批过期终态化、纯读修复、后台通知补发、纯读工具上下文修复）不生成提案，自动执行并写入报告。
4. `NeedsManualReconciliation` 的出口：需要 02 提供 `resolve_reconciliation(work_uid, resolution, expected_revision, expected_epoch)`。当前只能 `close_work` 关闭/归档（[50]），**不能「确认未执行后重试」**，这是必须补的跨模块接口。三种 resolution：
   - `MarkExecuted`：记录人工确认「已发生」+ 用户证据 → Run 以 `Interrupted` 终态化（不是成功）→ 不自动提交验收；用户可再开新 Run 重新观察外部状态；
   - `MarkNotExecutedAndRetry`：写 resolution 事实 → 允许同 Work 追加新 Run（`retried_from`）→ 走准入；
   - `Abandon`：Work → Closed/Rejected，保留证据。
5. 可见性：
   - 启动/重连输出 `RecoveryReport`，包含触发原因、自动动作、需要人工的提案、跳过项、死信、冲突证据；
   - `/work status` 显示每个 Work 的 Run 序号、最后好事件、未知结果、归档的迟到结果；
   - RPC 发 `work/recovery` 事件；TUI 显示 banner；报告不写进对话历史，作为 ephemeral 附件（I6），不持久化、不含密钥；
   - 提案通过 04 的收件箱投递；恢复不自己发通知。
6. 报告示例（用户可见，字段为示意）：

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

**理由**

- 恢复最怕「悄悄做了」和「悄悄没做」；类型化提案 + 报告让两者都可见。
- stale 提案必须失效，否则用户会对旧 Run 做决策，污染新 Run（open-swe 的 superseded 实践）。
- `NeedsManualReconciliation` 是终态；没有出口就等于 Work 只能关闭，无法继续，这是产品级缺陷。

**依据**

[44]（提案状态机与 superseded）、[45]（终态不可变）、[7]（`WorkRecoveryReport` 字段）、[9]（`NeedsManualReconciliation` 与 `is_final`）、[50]（当前只能关闭）、[4]（I6 ephemeral）、[18]（做可见的恢复）。

**反面证据与应对**

- 反面：提案疲劳（C8）。应对：只对不确定项提案；安全动作自动；同一 Work 多个提案合并；默认推荐动作放第一位。
- 反面：用户长期不处理，Work 永久卡住。应对：保留 `Defer` + 到期提醒（04）；不自动替用户选；可 `Abandon`。
- 反面：报告泄露密钥/敏感输出。应对：报告只放摘要与定位符，不放正文；定位符访问受权限控制。

**被否决的备选**

- 自由文本「请用户处理」：不可执行、不可审计。
- 沉默超时后自动重试：可能重复副作用。
- 恢复直接改 header 绕过提案：违反 02 边界。
- 用对话消息承载提案：会被压缩/摘要，丢失绑定。

### D6 重试是门控，不是循环：外部信号 + 错误类别 + 单层预算 + 阶梯

**决策**

1. 错误类别与重试性：

| 类别 | 子类 | 可重试 | 动作 |
|---|---|---|---|
| `Spec` | 不守规格、目标冲突 | 否 | 回 PM 重规划/升级 |
| `Orchestration` | 分工错误、信息未传递、依赖错序 | 否（步级） | PM 重规划/换人（05） |
| `Verification` | 验证不足、过早终止、证据不匹配 | 仅在有新外部信号时 | 重新验证/补证据，最多 3 次 |
| `Tool` | `Transient`（429/5xx/超时） | 是 | 退避重试，最多 3 次 |
| `Tool` | `Deterministic`（参数/权限/契约错） | 否 | 修参数/权限或升级 |
| `Tool` | `UnknownOutcome` | 否 | 人工对账（D2） |
| `Environment` | `Transient`（网络、provider 过载、临时磁盘满可清理） | 是 | 退避，3 次后转 `Interrupted` 可续跑 |
| `Environment` | `Permanent`（ENOSPC、只读 FS、缺二进制、权限拒绝） | 否 | 升级并给出修复建议 |
| `Unknown` | 无法分类 | 否 | 升级 |

2. 重试门（四条同时满足才允许）：
   - 错误类别可重试；
   - 有新外部信号（测试输出、编译器、工具错误、diff、证据），且信号 digest 与上一次不同；
   - 剩余预算足够；
   - 动作指纹（工具名 + 参数 digest + 目标资源）与上一次失败不同；相同指纹直接阻止并升级（MAST step repetition 15.7%）。
3. 反思只作为「生成新方案」的模型输入，必须消费外部信号；反思文本本身不是证据，不能单独触发重试（S4）。
4. 阶梯：`RetryStep`（08 执行）→ `SwitchStrategy`（换工具/参数/提示，08/05）→ `SwitchWorker`（新 Run、新 profile，05/07）→ `Escalate`（用户/PM）。每一级必须记录「为什么升级」和「新信号是什么」。
5. 预算（全部持久化，不只在内存）：
   - 每 step 重试 3 次；每 Work 续跑/新 Run 3 次；每 Work 重规划 3 次（05 的预算）；每 Work 恢复尝试 2 次（D9）；
   - 退避：工具 `base=500ms, factor=2, cap=30s, full jitter`；provider `base=1s, cap=5min`，最多 3 次；
   - 重试流量占比作为观测指标，目标 <10%（S7）；超过 80% 预算时报告告警。
6. 只在一层重试：工具执行器或 Run supervisor 二选一，不得叠加；恢复引擎本身不重试副作用；取消（`CancellationToken`）不是重试，超时不是重试，二者都要单独分类。
7. 跨重启的退避：`next_earliest_ms` 用墙钟计算，但读取时 clamp（若当前时间倒退或跨度超过 cap 的 4 倍，按 cap 处理），避免时钟跳变导致永不重试或立刻重试。

**理由**

- 无限/多层重试会放大故障（S8），且同一动作重复不会变好（S5）。
- 只有外部信号能打破「反思后更自信地错」（S4）；动作指纹能挡住最高频失败模式 step repetition（15.7%，S1）。
- 预算持久化才能跨重启生效，否则崩溃即可绕过。

**依据**

[24]（MAST）、[27]（self-critique）、[28]（τ-bench）、[30]（SRE）、[31]（AWS）、[22]（Temporal 重试策略）、[47]（Claude Code 529 重试上限）、[1]（§7 R-06 预算）、[11]（现有 `max_resume_attempts`）。

**反面证据与应对**

- 反面：预算过紧会放弃可恢复任务。应对：默认值可配置；到 80% 告警；用户可显式追加预算（生成 `RecoveryDecision`，有审计）。
- 反面：外部信号可能噪声大。应对：信号必须有类型与 digest；验证类信号优先；无信号不重试。
- 反面：provider 长时间过载时 3 次太少。应对：3 次后把 Run 标为 `Interrupted(network)` 可续跑，而不是 Failed；用户/宿主可恢复，不烧预算。

**被否决的备选**

- 无限重试/指数退避到天荒地老：挂死且掩盖故障。
- 只靠模型反思重试：S4 否定。
- 每层都重试：S8 的 243×。
- 静默换模型/换 profile：用户不可见，且改变行为。

### D7 错误分类对齐 MAST/TRAIL；故障定位以确定性证据为权威

**决策**

1. 五类错误与 MAST/TRAIL 的对齐（只对齐可对齐的部分，不宣称因果）。**MAST 只有三类（specification / inter-agent misalignment / task verification），没有独立的工具或环境类**；Kiana 单列 Tool/Environment 是运行时处置需要，不硬塞进 MAST：

| Kiana `ErrorClass` | 研究中的对应/近似类别 | 典型模式 | 定位依据 |
|---|---|---|---|
| `Spec` | MAST specification issues | disobey task spec；step repetition 按证据归此类或编排类 | 规格/验收条款 + 动作指纹 |
| `Orchestration` | MAST inter-agent misalignment | 信息未传递、忽略输入、分工冲突 | 委派事件、消息投递、依赖边 |
| `Verification` | MAST task verification | 过早终止、验证不足、证据不匹配 | 验证事件、证据版本/digest |
| `Tool` | MAST 未单列；TRAIL 的工具使用/执行类近似 | 工具错误、参数错、结果未知 | tool_call/result、exit code、结构化错误 |
| `Environment` | MAST 未单列；TRAIL 的执行类近似 | 超时、断网、ENOSPC、进程丢失 | 进程/网络/磁盘/时钟事件 |
| `Unknown` | 无对应 | 无法归类 | 升级，不猜 |

2. 定位算法（确定性优先）：
   - 输入是结构化事件时间线：model turn、tool dispatch/result、approval request/decision/execution、write、test、budget、verification、lease/epoch。
   - 每个事件标注 `ok | retryable_error | fatal_error | unknown` 与因果前驱。
   - 从终端失败沿因果链回溯，取「最早的必要失败事件」：若存在 fatal 事件，取最早的未被恢复的 fatal；若没有（静默/崩溃），取最后一个已持久事件 + `ProcessLost`；若预算耗尽，取最后一次预算扣减事件。
   - 归因：角色来自 Run 所有权（PM run/worker run/verifier）；工具来自 tool_call；上下文来自「决策引用的证据/事实版本是否缺失或过期」的 attestation，而不是模型猜测。
   - 输出 `FailureAttribution { class, step_id, run_id, role, tool, first_bad_event_id, evidence_locator, confidence, source }`；`source=Deterministic` 才可驱动重试/升级；`source=ModelHypothesis` 只能作为诊断提示，不能触发动作。
3. 模型可提供假设，但必须引用事件 ID；无引用则丢弃。假设与确定性结论冲突时，确定性结论优先。
4. 「首个坏事件」的边界：只回溯到本 Run 的最后一个已提交 checkpoint/return view；不跨 Work 归因；跨 Agent 的编排问题归到委派事件，不归到 Worker 的工具错误。
5. `Unknown` 必须显式输出，不允许为了好看强行归类；Unknown 的处置是升级，不是重试。

**理由**

- TRAIL 最好的联合定位只有约 11%，Who&When 步级 14.2%，模型自评不可作为权威（S2/S3/C6）。
- MAST 的头号模式是 step repetition，必须用动作指纹与定位器识别，而不是让模型「再想想」（S1）。
- 角色/工具/上下文的归因需要结构化证据，否则无法判断是 Worker 执行错、PM 分工错，还是上下文给了过期事实。

**依据**

[24]（MAST）、[25]（TRAIL）、[26]（Who&When）、[8]（审批/执行事件）、[15]（现有分类器）、[12]（checkpoint/证据）、[4]（context attestation）。

**反面证据与应对**

- 反面：确定性定位器只能覆盖已知模式，新故障会落 Unknown。应对：Unknown 升级 + 收集样本；模型假设只作提示；定期扩充定位规则。
- 反面：事件缺失（崩溃窗口）导致定位不到。应对：`ProcessLost` 作为一类明确结果；最后事件 + 执行事实足以定位到「派发后丢失」。
- 反面：归因角色可能引发团队互相甩锅。应对：报告只陈述证据，不做价值判断；PM 决策仍由 05 负责。

**被否决的备选**

- 让模型自评失败原因作为权威：S2/S3 否定。
- 只看 exit code：无法区分规格/编排/验证。
- 自由文本诊断：不可测量、不可重试门控。
- 把 Unknown 强行归入五类：掩盖未知。

### D8 checkpoint 必须绑定；恢复矩阵是发布门禁

**决策**

1. 上下文 checkpoint 升级为 v3，必须绑定：

```rust
pub struct WorkContextCheckpointV3 {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,          // 生成该摘要的 Run
    pub base_entry_id: String,   // 摘要覆盖的起点
    pub covered_entry_ids: Vec<String>,
    pub covered_digest: String,  // 覆盖 entry 内容的有序摘要
    pub summary: String,
    pub created_at_ms: u64,
    pub policy_version: u32,     // 3
    pub replay_schema_version: u32,
}
```

   使用规则：`work_uid` 必须相等；`covered_entry_ids` 必须全部仍存在且 `covered_digest` 复算一致；否则拒绝该 checkpoint，回退到原始 scoped 轨迹。旧 v2 checkpoint 无绑定，标记 `unbound=true`，只在没有 v3 且覆盖 entry 完整时作为「摘要提示」，不改变基线选择。
2. 文件 checkpoint 必须绑定 `(work_uid, run_id, tool_call_id, checkpoint_id)`；恢复时只恢复「AgentWriteLedger 记录为 agent 最后写入且当前内容哈希等于 agent 最后写入」的文件；用户改过的文件跳过并列出 `skipped_user_edits`；恢复是事务性的（先建 restore checkpoint，失败回滚）；**恢复文件不等于重跑工具**，恢复后 Run 仍按中断处理，需用户确认是否继续。
3. 续跑绑定（升级场景）：除现有 `profile_hash` 外，Resume 还必须校验 `tool_schema_hash` 与 `binary_version`（或 08 的 `contract_sha256`）。任一不匹配 → 不自动续跑，生成 `Resume` 提案并说明差异；不得用新工具契约解释旧 Run 的审批绑定。
4. 故障矩阵（发布门禁，全部要有确定性测试）：

| # | 故障点 | 注入方式 | 期望 |
|---|---|---|---|
| F1 | 审批决策前 kill -9 | SIGKILL | 审批仍 pending；无 dispatch；无合成失败 |
| F2 | 决策后、dispatch 前 kill | SIGKILL | 按 D1-6：TTL 内且绑定通过 → 同 Run 恰好执行一次；否则不执行并出提案 |
| F3 | dispatch 后、result 前 kill | SIGKILL | `outcome_unknown` + NeedsManualReconciliation；不重试 |
| F4 | result 写入后、transcript 前 kill | SIGKILL | 可重建结果（有 resultRef）或标记轨迹不完整；不重复副作用 |
| F5 | transcript 写后、finish 前 kill | SIGKILL | 以轨迹 + 账本完成 Run；不重复 |
| F6 | checkpoint 写中 kill | SIGKILL | 旧或新 checkpoint 完整二选一；无半截；重建成功 |
| F7 | 磁盘满（ENOSPC）在 dispatch 前 | 注入存储错误 | 不执行；typed error；进程不崩 |
| F8 | 磁盘满在 result 写入 | 注入存储错误 | outcome_unknown；不重试；报告可见 |
| F9 | 时钟后退/前进 | 虚拟时钟 | 顺序不变；TTL 派生可见；退避 clamp |
| F10 | 双进程同时恢复 | 两个进程 + lease/epoch | 只有一个写；另一个零写并退出 |
| F11 | 断网在 provider 调用中 | 网络故障注入 | 3 次退避后 `Interrupted(network)`，可续跑 |
| F12 | 断网在 unsafe 工具调用中 | 网络故障注入 | unknown outcome；不重试 |
| F13 | 后台任务 Queued 时进程丢失 | SIGKILL | `never_started`，不伪造成功 |
| F14 | 后台任务已派发后丢失 | SIGKILL | 按 work_backed/attempts 对账；不重复通知 |
| F15 | 升级后工具 schema 变化 | 改 schema 后重启 | 不自动续跑；提案说明差异 |
| F16 | 崩溃循环（同一签名） | 重复注入 | 2 次后死信；不无限重启 |

5. 写入顺序（durability 边界）固定为：审批决策 → dispatch 事实 → 副作用 → result 事实 → transcript → checkpoint → finish。每个箭头之间都是 kill 点，矩阵必须覆盖。

**理由**

- 现有上下文 checkpoint 只有 `work_uid/work_id/covered_entry_ids/summary/created_at_ms/policy_version`，不绑 Run/基线/digest（[13]），无法判断摘要是否覆盖了中断点；不绑定的 checkpoint 会把旧摘要套到新 Run 上。
- 文件恢复的安全边界已经存在（[12]），但必须把「恢复文件 ≠ 重跑工具」写死，否则会诱导重复副作用。
- 升级是常驻助手的常态；只校验 `profile_hash` 不够，工具契约变化会让旧审批/旧参数失效。

**依据**

[13]（checkpoint 现状）、[12]（AgentWriteLedger 与安全恢复）、[4]（I6/I11、§5 checkpoint）、[14]（resume 的 profile_hash 校验）、[2]（§2.4 绑定）、[16]（E2E-E 未验证）、[39][40]（崩溃注入方法）。

**反面证据与应对**

- 反面：全矩阵成本高（C7）。应对：F1–F6 用真实 SIGKILL 的进程内 E2E；F7–F12 用 `kiana-durable` 故障注入；F13–F16 用模拟；CI 跑有界子集，夜间跑全量。
- 反面：checkpoint 绑定会让旧 checkpoint 全部失效，恢复变慢。应对：旧 v2 只作提示；v3 生成后自然替换；恢复优先原始轨迹，正确性优先于速度。
- 反面：文件恢复仍可能覆盖用户改动。应对：哈希比对 + ledger + 用户确认三重；跳过即报告。

**被否决的备选**

- 无绑定 checkpoint：会把旧摘要套到新 Run。
- 自动恢复文件并自动重跑工具：重复副作用。
- 只校验 profile_hash：升级后工具契约漂移。
- 用「优雅关闭」假设替代 kill -9 测试：真实崩溃不优雅。

### D9 崩溃循环要有上界：签名、预算、死信

**决策**

1. 崩溃签名 `crash_signature = hash(phase, work_uid, run_id, last_persisted_event_id, error_class)`；恢复状态持久化在独立小文件/表中；**每次恢复尝试前先写入 `recovery_attempts += 1` 与 `in_flight=true`**，因此「在恢复过程中崩溃」也会被计数。
2. 阈值：`recovery_attempts` 达到 2 仍失败，或同一 `crash_signature` 连续出现 2 次 → 进入死信 `DeadLetter { signature, attempts, first_seen_ms, last_seen_ms, evidence_ref, remediation }`；Work → `NeedsManualReconciliation`；不再自动恢复。
3. 启动总预算：默认 30s；超过则输出 partial 报告，未处理 Work 保持非终态，允许显式继续；启动顺序：pending approval → 在途 Run → 后台任务 → 迟到归档，与 D1 的阶段一致。
4. 死信的清除只能由用户 `RecoveryDecision` 执行（`ClearDeadLetter`），清除后重置计数并记录审计；不得自动清除。
5. 恢复尝试计数与 Run 的 `attempts` 分开：`attempts` 是业务续跑次数，`recovery_attempts` 是崩溃循环计数；二者都展示。

**理由**

- 没有上界，一个确定性崩溃的 Work 会让每次启动都崩，用户永远进不来（DBOS 的 max recovery attempts 同此考虑）。
- 签名能区分「同一个 bug」和「不同故障」，避免误杀。
- 死信可见、可清除，避免把 Work 永久静默。

**依据**

[21]（max recovery attempts → dead letter）、[11]（现有 `attempts`/`max_resume_attempts`）、[38]（确定性崩溃注入）、[9]（NeedsManualReconciliation）。

**反面证据与应对**

- 反面：阈值太低会误杀可恢复任务。应对：2 次是默认，可配置；死信保留证据与修复建议；用户可清除。
- 反面：恢复状态本身写失败。应对：写失败则本次不恢复，报告 `RecoveryStateUnavailable`；不猜。
- 反面：死信 Work 占着非终态。应对：`NeedsManualReconciliation` 是终态，允许 `Abandon`；不会阻塞新 Work。

**被否决的备选**

- 无限自动恢复：启动循环。
- 一次失败就死信：误杀。
- 自动清除死信：掩盖根因。
- 把崩溃计数混进 `attempts`：业务续跑与崩溃循环混淆。

### D10 落点：先增强 `kiana-session`/`kiana-session-core`，不新建 crate

**决策**

1. 纯类型与规划器落在 `kiana-session-core::recovery`：`RecoveryFacts`、`RecoveryPlan`、`RecoveryAction`、`ErrorClass`、`FailureAttribution`、`EffectClass`；**不依赖 `kiana-session`**（避免循环依赖），由 `kiana-session` 把审批/账本/运行时的类型映射进去。
2. 编排落在 `kiana-session`：`RecoveryEngine`（`agent_session/startup_recovery.rs`）、审批折叠与执行事实（`approval_broker.rs`）、提案/决策 API（新 `agent_session/recovery_protocol.rs`）、checkpoint v3（`work_context.rs`）、后台对账（`background/`）、报告事件（`agent_events.rs`）。
3. 故障注入与确定性模拟落在 `kiana-durable`：包装 `Storage` 注入 ENOSPC/部分写/延迟；虚拟时钟用于退避与 TTL 测试；不改生产存储格式。
4. UI/RPC 落在 `kiana-interactive` 与现有 RPC/print 层；评测落在 `kiana-evals`；不新增第二个恢复状态存储。
5. 暂不新建 `kiana-recovery` crate。抽出条件（满足任一才考虑）：daemon/host 需要在不依赖 `kiana-session` 的情况下执行恢复；纯类型超过约 2k LOC；出现无法通过接口隔离的依赖环。
6. 线程与取消：恢复运行在会话所属的 `tokio::task::LocalSet` 上，不把 `!Send` 会话状态丢到多线程；长 IO 用 async，但状态变更仍在本地任务内；所有等待/重试沿调用链传 `CancellationToken`，不用轮询/超时替代取消。
7. 序列化：恢复事实、提案、报告、checkpoint 的落盘/协议 JSON 一律走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`），本模块不直接调用 `serde_json`；新增/修改格式走 `replay_schema_version`/`policy_version` 迁移。

**理由**

- 现有 `plan_recovery`/`plan_manager_recovery` 已在 `kiana-session-core`（[6]），扩展它比重写便宜；`recover_work` 在 `kiana-session`，天然是编排层。
- 新建 crate 会增加依赖边与发布成本；当前代码量不支持。
- 恢复涉及 `!Send` 会话状态，必须遵守 LocalSet 约束。

**依据**

[6]（core 纯分类器）、[7]（session 编排）、[8]（broker）、[13]（work_context）、[11]（background）、[4]（序列化/编译约束）、[16]（E2E 位置）。

**反面证据与应对**

- 反面：`kiana-session-core` 不应知道审批类型，映射层可能膨胀。应对：只定义中性 facts，映射集中在 `kiana-session` 的一个模块；超过 2k LOC 再评估抽出。
- 反面：恢复逻辑散在多个文件。应对：`RecoveryEngine` 是唯一入口，其他文件只提供数据/执行动作。
- 反面：故障注入改动生产代码。应对：只在 `#[cfg(test)]`/feature 下包装，生产路径零成本。

**被否决的备选**

- 新建 `kiana-recovery`：当前无必要，增加依赖边。
- 把恢复放进 `kiana-durable`：durable 是存储抽象，不知道 Work/审批。
- 在 UI 层做恢复：不可测试、不可审计。
- 多线程执行恢复：违反单线程事件循环约束。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 以下为接口草图；实际持久化 JSON 统一经 `kiana-json` 序列化，字段名以 wire schema 为准，示例省略 serde 属性。

### 恢复输入与计划

```rust
pub struct RecoveryFacts {
    pub now_ms: u64,
    pub trigger: RecoveryTrigger,
    pub approvals: Vec<ApprovalFact>,          // request/decision/execution 折叠后的权威视图
    pub executions: Vec<ExecutionFact>,        // 所有两阶段执行事实
    pub runs: Vec<RunFact>,                    // run_seq/revision/epoch/lease/terminal
    pub transcript: TranscriptFacts,           // 尾部队列、悬挂调用、最后 entry
    pub background: Vec<BackgroundFact>,       // attempts/terminal_seq/work_backed
    pub lease: LeaseView,                      // 本进程是否有权处理
}

pub enum RecoveryTrigger {
    Startup { process_lost: bool },
    Reconnect { network_lost: bool },
    UserResume { work_uid: String },
    BackgroundSweep,
}

pub struct RecoveryPlan {
    pub classification: RecoveryClass,
    pub actions: Vec<RecoveryAction>,
    pub conflicts: Vec<SourceConflict>,
    pub report: RecoveryReport,
}

pub enum RecoveryAction {
    HoldPendingApproval { approval_id: String },
    ResumeApprovedExecution { approval_id: String, run_id: String },
    MarkOutcomeUnknown { execution_key: ExecutionKey, reason: UnknownReason },
    SynthesizeToolResult { tool_call_id: String, outcome: ToolOutcome, evidence: String },
    FinalizeRun { run_id: String, terminal: TerminalKind, evidence: String },
    ArchiveLateResult { receipt: LateResult },
    RebuildContext { work_uid: String, checkpoint: CheckpointBinding },
    Propose(RecoveryProposal),
}

pub enum SourceConflict {
    ApprovalVsLedger { approval_id: String, run_id: String, detail: String },
    LedgerVsTranscript { run_id: String, detail: String },
    ExecutionVsTranscript { tool_call_id: String, detail: String },
    LeaseConflict { work_uid: String, epoch: u64 },
}
```

**强制顺序**：`RecoveryEngine::plan` 的签名要求 `RecoveryFacts` 含 `approvals` 与 `executions`；不提供只给 transcript 的生产入口。四阶段是 `plan` 的内部实现，`apply` 只能按 `actions` 顺序执行。

### 执行事实与效果类别

```rust
pub enum EffectClass {
    PureRead,
    IdempotentWrite,
    Compensable,
    UnsafeToRetry,
    Unknown, // 按 UnsafeToRetry 处理
}

pub struct ExecutionKey {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub tool_call_id: String,
    pub args_digest: String,
}

pub enum ExecutionPhase {
    Dispatched {
        effect: EffectClass,
        tool: String,
        resource_scope: String,
    },
    Result {
        status: EffectStatus,       // succeeded | failed | unknown
        output_digest: Option<String>,
        result_ref: Option<String>, // 有界结果引用，不内联大输出
    },
    OutcomeUnknown {
        reason: UnknownReason,      // process_lost_after_dispatch | network_partition | result_write_failed
    },
}

pub struct ExecutionFact {
    pub key: ExecutionKey,
    pub approval_id: Option<String>,
    pub phase: ExecutionPhase,
    pub at_ms: u64,
    pub policy_version: u32,
}
```

### 错误、定位与重试

```rust
pub enum ErrorClass {
    Spec,
    Orchestration,
    Verification,
    Tool(ToolSubclass),      // Transient | Deterministic | UnknownOutcome
    Environment(EnvSubclass),// Transient | Permanent
    Unknown,
}

pub struct FailureAttribution {
    pub class: ErrorClass,
    pub run_id: String,
    pub step_id: Option<String>,
    pub role: AgentRole,          // Pm | Worker | Verifier | Tool | Host
    pub tool: Option<String>,
    pub first_bad_event_id: String,
    pub evidence_locator: EvidenceLocator,
    pub confidence: Confidence,
    pub source: AttributionSource, // Deterministic | ModelHypothesis
}

pub struct RetryBudget {
    pub max_step_retries: u8,
    pub used_step_retries: u8,
    pub max_run_attempts: u8,
    pub used_run_attempts: u8,
    pub max_replans: u8,
    pub used_replans: u8,
    pub consecutive_failures: u8,
    pub next_earliest_ms: Option<u64>,
}

pub enum RetryAction {
    RetryStep { reason: String, signal_digest: String },
    SwitchStrategy { reason: String, signal_digest: String },
    SwitchWorker { reason: String },
    Escalate { reason: String },
    Stop { reason: String },
}

pub struct ExternalSignal {
    pub kind: SignalKind,       // Test | Compiler | ToolError | Diff | Evidence | Network
    pub event_ids: Vec<String>,
    pub digest: String,
}
```

### 提案与决策

```rust
pub struct RecoveryProposal {
    pub proposal_id: String,
    pub mode: RecoveryMode,           // ResumeForward | RebuildContext | RestoreWorkspace | ReplayUserPrompt
    pub action: ProposalAction,
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub run_seq: u64,
    pub terminal_seq: Option<u64>,
    pub epoch: u64,
    pub plan_hash: String,
    pub evidence: Vec<EvidenceLocator>,
    pub created_at_ms: u64,
    pub state: ProposalState,
}

pub enum ProposalAction {
    Resume,
    RetryStep { step_id: String, signal_digest: String },
    MarkExecuted { execution_key: ExecutionKey },
    MarkNotExecutedAndRetry,
    Abandon { reason: String },
    RestoreWorkspace { checkpoint_id: String },
    ReviewLateResult { receipt_id: String },
    Defer { until_ms: u64 },
    Escalate { reason: String },
}

pub enum ProposalState {
    Pending,
    Applied,
    Rejected,
    Superseded,
    Escalated,
    Expired,
}

pub struct RecoveryDecision {
    pub proposal_id: String,
    pub expected_plan_hash: String,
    pub decision: Decision, // Apply | Reject | Defer | Escalate
    pub decided_by: Decider, // User | HostPolicy
    pub at_ms: u64,
}
```

### 报告与死信

```rust
pub struct RecoveryReport {
    pub report_id: String,
    pub session_id: String,
    pub trigger: RecoveryTrigger,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub partial: bool,
    pub works: Vec<WorkRecoverySummary>,
    pub auto_actions: Vec<ActionRecord>,
    pub proposals: Vec<RecoveryProposal>,
    pub conflicts: Vec<SourceConflict>,
    pub skipped: Vec<SkippedWork>,
    pub dead_letters: Vec<DeadLetter>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct WorkRecoverySummary {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub run_seq: u64,
    pub observed: ObservedState,   // Live | Terminal | Interrupted | Unknown
    pub verdict: RecoveryVerdict,  // Continue | HoldApproval | NeedsHuman | Archived | SkipLive
    pub last_good_event_id: Option<String>,
    pub needs: Vec<String>,
}
```

### 引擎接口

```rust
impl RecoveryEngine {
    /// 唯一入口；四阶段顺序在内部固定。
    pub async fn run(
        &self,
        facts: RecoveryFacts,
        cancel: &CancellationToken,
    ) -> Result<RecoveryReport, RecoveryError>;

    /// 只读预览，不写任何事实。
    pub async fn preview(&self, facts: RecoveryFacts) -> RecoveryPlan;

    /// 执行已确认的计划；每个 action 带幂等键，重复 apply 不重复生效。
    pub async fn apply(
        &self,
        plan: RecoveryPlan,
        decisions: &[RecoveryDecision],
        cancel: &CancellationToken,
    ) -> Result<AppliedRecovery, RecoveryError>;

    /// 迟到/重复回执入口；只归档。
    pub async fn on_late_result(&self, receipt: LateResult) -> Result<LateResultVerdict, RecoveryError>;

    /// 提案与决策；过期提案返回 Superseded。
    pub fn propose(&self, proposal: RecoveryProposal) -> Result<(), ProtocolError>;
    pub async fn decide(&self, decision: RecoveryDecision) -> Result<ApplyOutcome, ProtocolError>;
}
```

## 与其他模块的接口

| 对端 | 本模块提供 | 本模块需要 | 禁止 |
|---|---|---|---|
| work-ledger（02） | 恢复事实、对账结论、提案、迟到归档请求 | `run_seq`、`terminal_seq`、`revision`、`owner_epoch`、lease、CAS finish、`LateResultArchived`、`resolve_reconciliation`（待补） | 直接改 header；静默重放 journal；自造 Run 顺序 |
| approval-broker / human-attention（04） | 审批悬空/过期的对账结果、提案、死信通知 | 审批 request/decision/execution 事实、TTL 视图、收件箱投递、过期派生 | 自动批准；绕过 TTL；自己发通知 |
| pm-orchestrator（05） | 错误分类、剩余预算、失败定位、升级建议 | 重规划/换人决策、预算、验收请求 | 替 PM 重规划；静默换模型 |
| plan-task-graph（06） | 失败节点归因、图版本证据 | 图版本、节点状态、依赖边 | 修改节点状态 |
| worker-delegation（07） | 子 Run 中断/可续跑结论、副作用未知标记 | 子 Run 状态、宿主关闭语义、委派记录 | 父级自动重试子级副作用 |
| worker-runtime（08） | 执行事实协议、重试门、step 证据 | step journal、return view、heartbeat、`contract_sha256` | 直接写 step journal；绕过门控重试 |
| context-compiler（12） | recovery ephemeral、checkpoint 绑定、scope 诊断 | scope 状态、attestation、编译错误 | 拼请求；把恢复摘要提升为 system |
| acceptance-gate | `outcome_unknown`/迟到证据标记 | 验收结论、产物版本/digest | 改 Accepted；用 stale 证据验收 |
| audit-trace | 恢复事件（report/proposal/decision/action/dead letter） | 审计写入与保留 | 定义审计格式 |
| work-scheduler | 续跑准入请求 | 准入结果、队列状态 | 绕过准入；恢复插队 |
| background tasks | 后台对账/通知补发 | `attempts`、`terminal_seq`、`work_backed`、输出引用 | 重复通知；对 work_backed 用通用 sweep |
| TUI/RPC/print | `RecoveryReport`、提案、状态查询 | 渲染与确认入口 | UI 直接写状态 |
| `kiana-durable` | 故障注入场景（仅测试） | 存储包装、虚拟时钟 | 生产路径引入模拟故障 |
| permission engine | 效果类别所需的只读/写判定 | 权限结果、命令分析 | 重新裁决权限 |

## Kiana 现状差距与落地切入点

### 已有资产（可直接复用）

| 资产 | 位置 | 说明 |
|---|---|---|
| 纯恢复分类器 `RecoveryClass`/`CanonicalRepair`/`RecoveryPlan` | `crates/kiana-session-core/src/recovery.rs:60,183,241,443,626` [6] | 已有 Clean/InterruptedPrompt/InterruptedTurn/DegradedHistory；合成结果带 `kianaRecovery` 标记 |
| `recover_work` 审批优先折叠 | `crates/kiana-session/src/agent_session/startup_recovery.rs:203-360` [7] | 已处理 Pending/ApprovedPendingExecution/Denied/Expired、live、resumable、NeedsManualReconciliation |
| 两阶段审批执行事实 | `crates/kiana-session/src/approval_broker.rs:218,287,297` [8]；`subagent/runtime.rs:1140-1300` [17] | dispatch 前置 fail-closed；result 写失败只诊断 |
| 审批执行绑定重校验 | `subagent/runtime.rs:1140-1230` [17] | argsDigest/resourceScope/policyVersion/profileHash/permission_mode 重校验 |
| replay intent/dispatched 标记 | `agent_session/approval.rs:81-85`；`recovery_api.rs:15-75` [10] | 已有去重与「先 intent 后 dispatched」 |
| 后台 journal 的 attempts/terminal_seq/work_backed | `background/journal.rs:100-200`；`background/mod.rs:980-1060` [11] | 已有 resume 上界、通知去重、Work 权威跳过 |
| 文件 checkpoint + AgentWriteLedger 安全恢复 | `checkpoint/mod.rs:67,371`；`checkpoint/ledger.rs` [12] | 只恢复 agent 写过的文件，跳过用户编辑，事务回滚 |
| Work 上下文 checkpoint | `work_context.rs:104-123,198-215` [13] | 已有 coveredEntryIds，但未绑 Run/基线/digest |
| `WorkRecoveryReport` | `subagent/work_store.rs:1128-1139` [9] | terminalized/resumable/skipped_live/awaiting_approval/needs_reconciliation |
| 恢复相关测试 | `tests/approval_recovery.rs`、`tests/replay_marker.rs` [10] | 已有顺序与标记的回归基础 |

### 差距与落地切入点

| # | 差距 | 现状 locator | 影响 | 切入点 | 优先级 |
|---|---|---|---|---|---|
| G1 | **恢复顺序倒置**：`AgentSession::new` 里先 `plan_manager_recovery` + `apply`，`recover_work` 在 `sdk.rs:872` 才跑 | `core_init.rs:65-80`；`sdk.rs:872` [15] | 一个实际在等审批的悬挂 tool call 会被合成成失败，审批被吞；这是 P0 正确性缺陷 | 让 `plan_recovery` 接收 `RecoveryFacts`；审批拥有的调用不合成；把修复移到审批折叠之后，或统一为一个 `RecoveryEngine` 在 `sdk.rs` 调用 | P0 |
| G2 | 分类器审批盲：`plan_manager_recovery(&SessionManager)` 只读轨迹 | `recovery.rs:626` [6] | 无法区分 pending / denied / dispatched-no-result | 新增中性 `ApprovalFact`/`ExecutionFact` 输入；保留旧函数仅测试 | P0 |
| G3 | 合成结果把 unknown 写成 failed（固定文案「was not retried」但 `is_error:true`，语义是失败）；`details` 由 `serde_json::json!` 构造，需确认整条消息落盘仍经 kiana-json | `recovery.rs:501-533` [6] | 诱导模型重试；重复副作用；JSON 字节稳定性风险 | 增 `ToolOutcome::{Failed, OutcomeUnknown}`；unknown 带 `outcomeUnknown:true`/`effectClass`；只在 denied/expired/纯读场景用 failed；details 的键序与数字格式由 kiana-json 统一处理 | P0 |
| G4 | `tip_run` 用 `finished_at_ms` 排序 | `work_store.rs:1075-1090` [9] | 休眠/时钟跳变下选错当前 Run | 依赖 02 的 `run_seq`；本模块不自行排序 | P0（依赖 02） |
| G5 | 已批准但未派发的 Run 只报告 `awaiting_approval`，不继续也不提案 | `startup_recovery.rs:230-310` [7] | 用户以为在跑，实际卡住 | 按 D1-6 实现 `ResumeApprovedExecution`：TTL 内且绑定通过则同 Run 恰好执行一次；否则不执行并出提案 | P1 |
| G6 | 两阶段事实只覆盖审批门控的子 Agent 工具（父会话是否走同一协议本会话未核实）；`result` 只记 status，无输出引用 | `runtime.rs:1177-1290` [17] | 不可逆工具副作用无法对账；轨迹丢失无法重建 | 推广 `kiana.tool.execution` 到所有 `UnsafeToRetry`/`Compensable`；result 增 `outputDigest`/`resultRef` | P1 |
| G7 | 没有效果类别注册表；只有 `is_mutating_tool` 布尔 | `checkpoint/mod.rs:67` [12] | 无法区分 read/idempotent/compensable/unsafe | 新增 `EffectRegistry`；内置 + 权限分析；MCP 注解只作提示；未知 fail-closed | P1 |
| G8 | 无类型化提案/决策；`WorkRecoveryReport` 只在内部 | `work_store.rs:1128` [9] | 用户看不到、无法处理 | `recovery_protocol.rs` + 报告事件 + UI/RPC | P1 |
| G9 | `NeedsManualReconciliation` 只能 `close_work`，不能「确认未执行后重试」 | `work_api.rs:450-495` [50] | 未知结果 Work 永久卡住 | 请 02 提供 `resolve_reconciliation`；本模块出提案 | P1（依赖 02） |
| G10 | 重试预算只在后台 `max_resume_attempts`；Work 的 `attempts` 无预算/退避/不可重试类 | `background/mod.rs:1037` [11]；`work_store.rs` [9] | 崩溃/重试可绕过预算 | 持久化 `RetryBudget`；按 D6 门控；跨重启生效 | P1 |
| G11 | checkpoint 未绑 Run/基线/digest | `work_context.rs:110-123` [13] | 旧摘要可能套到新 Run | v3 绑定 + 旧版保守降级 | P1 |
| G12 | 无错误分类/定位器；失败原因多为自由文本 | 现状无统一结构 | 无法做重试门控/归因/评测 | `ErrorClass` + `FailureAttribution` + 确定性定位器；先覆盖注入故障 | P1 |
| G13 | 无崩溃签名/死信；恢复可能无限重启 | 现状无 | 启动循环 | D9 | P2 |
| G14 | 无 replay schema/version/unreplayable | `recovery_api.rs` [10] | 调试重放不可复现 | 标记增字段；离线重放器 | P2 |
| G15 | 无 kill -9/ENOSPC/时钟/双进程矩阵；E2E-E 未执行 | `product_e2e.rs:13-14`；`INTEGRATION-HARDENING.md:43,246-247` [16] | 恢复正确性只在纸面 | `kiana-durable` 注入 + 真实 SIGKILL E2E | P0（kill -9）/P2（其余） |
| G16 | 无 `owner_epoch` fencing（02 D6 待实现） | `work_store.rs` [9]；02 文档 | 双进程可能都写 | 依赖 02；本模块只消费 epoch | P0（依赖 02） |
| G17 | recovery ephemeral 的作用域隔离依赖 CTX-02；memory 隔离仍有缺口 | `INTEGRATION-HARDENING.md:37` [16]；`CONTEXT-INVARIANTS.md` I6 [4] | 恢复附件可能泄漏到别的 Work | 复用 12 的 scope；恢复附件带 work_uid/来源 hash | P1 |
| G18 | 升级后只校验 `profile_hash`，不校验工具 schema/二进制版本 | `subagent.rs:504-760` [14] | 新契约解释旧 Run | Resume 绑定 `tool_schema_hash`/`binary_version` | P1 |

### 落地顺序（按正确性门禁，不按文件顺序）

1. **P0（先修正确性）**：G1 + G2 + G3 + G15（kill -9 E2E）；同时等 02 的 G4/G16 落地。P0 未过，不发布恢复相关功能。
2. **P1（可用与可见）**：G5 + G6 + G7 + G8 + G9 + G10 + G11 + G12 + G14 + G17 + G18。
3. **P2（韧性与评测）**：G13 + 全故障矩阵 + 指标看板 + 真实轨迹分类评测。

## 验证与评测

### 确定性测试（全部可在 CI 重跑）

| # | 场景 | 断言 | 落点 |
|---|---|---|---|
| T1 | pending approval + 同一 tool call 悬挂 | 不合成失败；审批仍 pending；报告 `HoldPendingApproval` | `kiana-session` 恢复测试 |
| T2 | 决策后、dispatch 前 kill | 按 D1-6：TTL 内且绑定通过 → 同 Run 恰好执行一次；否则不执行并出提案；无重复 | `product_e2e` + SIGKILL |
| T3 | dispatch 后、result 前 kill | `outcome_unknown`；`NeedsManualReconciliation`；零重试 | `product_e2e` |
| T4 | result 后、transcript 前 kill | 有 `resultRef` 时可重建；无则标轨迹不完整；不重复副作用 | `kiana-session` + 注入 |
| T5 | transcript 后、finish 前 kill | 以轨迹 + 账本完成 Run；不重复 | `product_e2e` |
| T6 | checkpoint 写中 kill | 旧/新完整二选一；无半截；重建成功 | `kiana-durable` |
| T7 | 迟到 Run 结果 | `LateResultArchived`；header/tip/验收不变；`/work status` 可见 | `kiana-session` |
| T8 | 重复回执同 `terminal_seq` | 只展示一次；第二次幂等；无第二次副作用 | `background` 测试 |
| T9 | 时钟后退/前进 2 小时 | 顺序不变；TTL 派生正确；退避 clamp；不提前执行 | 虚拟时钟 |
| T10 | dispatch 前 ENOSPC | 不执行；typed error；进程不崩 | `kiana-durable` |
| T11 | result 写入 ENOSPC | `outcome_unknown`；不重试；报告可见 | `kiana-durable` |
| T12 | 双进程同 Work 恢复 | 只有一个写；另一个零写退出；epoch 拒绝旧写 | 进程级 E2E |
| T13 | provider 断网 | 3 次退避后 `Interrupted(network)` 可续跑；无工具副作用 | 网络注入 |
| T14 | unsafe 工具断网 | `outcome_unknown`；不重试 | 网络注入 |
| T15 | 同一签名崩溃循环 | 2 次后死信；不再自动恢复；可手动清除 | 进程级 E2E |
| T16 | 无新信号 / 相同动作指纹的重试 | 被阻止；有信号且指纹不同才允许 | `worker-runtime` 单测 |
| T17 | 五类错误 × 四步合成轨迹 | 分类、首个坏事件、角色、工具定位精确匹配 | `kiana-evals` 合成 fixture |
| T18 | checkpoint 绑定不匹配/缺失 | 拒绝 checkpoint，回退原始轨迹；不注入旧摘要 | `context-compiler` 测试 |
| T19 | 审批 TTL 在停机期间过期 | 派生 Expired；不执行；报告可见 | 虚拟时钟 |
| T20 | 升级后工具 schema 变化 | 不自动续跑；提案说明差异 | `kiana-session` |

### 评测指标（可证伪）

| 指标 | 定义 | 目标/阈值 | 证伪条件 |
|---|---|---|---|
| 中断恢复正确率 | F1–F16 矩阵中「状态与副作用都正确」的用例占比 | **100%**（硬门禁） | 任一用例错误即阻塞发布 |
| 重复副作用率 | 恢复过程中重复执行 `UnsafeToRetry` 的次数 / 恢复 Run 数 | **0**（硬门禁） | 出现 1 次即 P0 事故 |
| 审批吞噬率 | 被合成成失败/关闭的 pending approval 数 / pending 总数 | **0**（硬门禁） | 出现 1 次即 P0 |
| 迟到覆盖次数 | 迟到/重复结果改变当前 Run、tip 或验收的次数 | **0**（硬门禁） | 出现 1 次即 P0 |
| 静默冲突解决数 | 三源冲突未生成提案/报告就自动选边的次数 | **0**（硬门禁） | 出现 1 次即 P0 |
| 恢复可见率 | 有报告且需要人工时提案已投递的恢复会话 / 全部恢复会话 | **100%** | <100% 需解释 |
| 恢复耗时 | 启动恢复 p95（≤50 Work、≤10 万 entry） | ≤2s；总预算 30s | 超预算即 partial，不得拖死启动 |
| 重试有效率 | 有新外部信号且最终成功的重试数 / 全部重试数 | ≥50% | <30% 说明门控失效 |
| 无效重试率 | 与上次动作指纹相同的重试数 / 全部重试数 | **0** | 出现即门控 bug |
| 重试流量占比 | 重试调用 / 总调用 | <10% | 超过即告警 |
| 分类一致率 | `ErrorClass` 与人工标注的一致率（100 条真实轨迹） | Cohen's κ ≥0.6 | <0.4 需重做分类 |
| 定位命中率 | 合成故障 top-1 = 100%；真实轨迹 top-3 ≥50% | 见左 | 低于阈值需扩充规则或标 Unknown |
| 死信抑制率 | 崩溃循环在 ≤2 次内停止的占比 | 100% | 任一无限循环即 P0 |
| 恢复后人工忽略率 | 提案 7 天未处理的比例 | <30%（观测） | 过高说明提案设计/UX 有问题 |

### 评测方法

1. **确定性故障注入套件**：`kiana-durable` 包装存储/网络/时钟，覆盖 F1–F16；CI 每次跑；夜间跑全量 + 真实 SIGKILL。
2. **真实轨迹回放（只读）**：从历史会话抽 100 条失败轨迹，人工标注五类与首个坏事件；比较分类与定位；只用于评测，不用于恢复执行。
3. **A/B 对照（恢复策略）**：同一故障脚本分别用「顺序倒置的旧路径」与「D1 新路径」，断言旧路径出现审批吞噬/伪造失败，新路径为 0；这是本模块的回归证明，不做模型能力对比（PM 评测归 05）。
4. **不做的评测**：不比较「恢复后模型回答质量」；不声称恢复能提升任务成功率；只证明状态正确、副作用不重复、可见。

## 未解决风险

| # | 风险 | 影响 | 缓解 | 负责 |
|---|---|---|---|---|
| R1 | 存储层 fsync/原子性未审计；现有 JSONL/SQLite 的持久化语义没有完整保证 | kill -9 后可能丢最后一条事实，恢复判断失真 | 对不可逆动作强制 durable；补 fsync/崩溃测试；F1–F8 门禁 | 存储层 + 本模块 |
| R2 | 三源不一致收敛无直接研究（U2），全是设计判断 | 规则可能过严/过松 | 冲突一律人工；用 F 矩阵与真实轨迹验证；规则可配置但默认 fail-closed | 本模块 |
| R3 | MCP/扩展工具的效果分类不可靠；服务器可谎报只读 | 误重试导致副作用 | 未知默认 unsafe；注解只作提示；审计异常 | 本模块 + 安全 |
| R4 | 「已批准未执行」自动续跑可能违背用户当前意愿（长时间停机后） | 执行过期意图 | TTL 过期不执行；同 Run 一次执行前重校验绑定；或只出提案 | 本模块 + 04 |
| R5 | 升级后工具 schema/二进制变化，只校验 profile_hash 不够 | 新契约解释旧 Run | D8 的 `tool_schema_hash`/`binary_version` 绑定 | 本模块 + 08 |
| R6 | 死信可能把可恢复 Work 永久搁置 | 用户工作卡住 | 死信可见、可清除、带修复建议；默认阈值 2 可调 | 本模块 + UI |
| R7 | 墙钟/TTL/退避在休眠、NTP、手动改时间下语义不稳 | 提前/延后执行 | 顺序只用 seq/epoch；TTL 用派生视图；退避 clamp | 本模块 + 02 |
| R8 | 确定性定位器覆盖有限，新故障落 Unknown | 重试门控失效或误升级 | Unknown 一律升级；模型假设只作提示；样本回流 | 本模块 |
| R9 | 提案疲劳/通知疲劳 | 用户忽略关键对账 | 只对不确定项提案；合并；推荐动作优先；指标观测 | 本模块 + 04 |
| R10 | 大 transcript 恢复慢，启动预算可能不够 | 启动卡顿/partial | 只读尾部与结构化事实；checkpoint 加速；30s 预算 + 继续入口 | 本模块 |
| R11 | 恢复期间磁盘满（ENOSPC）导致报告/死信写不下 | 恢复本身失败 | 预留空间；报告降级到 stderr/内存；F7/F8 测试 | 本模块 |
| R12 | 双进程/daemon 模式未来引入，`owner_epoch` 尚未实现 | 并发恢复写 | 依赖 02 D6；未实现前只支持单进程，并在文档声明 | 02 + 本模块 |
| R13 | 02 的 `run_seq`/`resolve_reconciliation` 未落地 | D3/G4/G9 阻塞 | 作为跨模块依赖排期；未落地前本模块不宣称恢复完整 | 02 |
| R14 | 恢复报告可能含敏感路径/命令 | 泄漏 | 只放摘要与定位符；正文按权限读取；报告不进对话历史 | 本模块 + 安全 |
| R15 | 合成工具结果会改变模型后续行为 | 模型可能基于 unknown 做出错误计划 | 文案明确「不要重试、报告用户」；PM 收到结构化标记；验收拒绝 unknown | 本模块 + 05 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：本地 `reference_project` 引用按任务规则视为可信，本轮抽查了 [19][20] 两处；其余 Kiana 源码为本会话直接读取。调研条目以「调研核查」标注；被修正的条目使用修正后的口径，正文不采用旧口径。未核实条目只列在附录，不支撑决策。

| # | 文献/证据 | locator | 状态 |
|---|---|---|---|
| [1] | Kiana `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` | §1 身份、§2 v2 账本、§4 `select_tip_run`、§5 生命周期、§7 R-11、§11 状态 | 已核实（本会话通读） |
| [2] | Kiana `docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md` | §2.3 恢复顺序与跨存储规则（:51-64）；§2.4 绑定与两阶段；§2.7 状态 | 已核实（本会话读取） |
| [3] | Kiana `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` | §5 安全与审批（:100-112）；§7 重启语义表（:124-134）；§8 J3（:141-142） | 已核实（本会话读取） |
| [4] | Kiana `docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md` | I1–I12（:62-75）；§4 编译顺序（:100-112）；§5 checkpoint（:114-130）；§7 ephemeral（:147-153） | 已核实（本会话通读） |
| [5] | Kiana `docs/implementation/kiana-v1/THREAT-MODEL.md` | T8/T11/T16/T19 | 已核实（调研阶段通读） |
| [6] | Kiana `crates/kiana-session-core/src/recovery.rs` | `RecoveryClass` :60；`CanonicalRepair` :183；`RecoveryPlan` :241；`plan_recovery` :443；`synthetic_failed_tool_result` :501-533；`plan_manager_recovery` :626 | 已核实（本会话） |
| [7] | Kiana `crates/kiana-session/src/agent_session/startup_recovery.rs` | `recover_work` :203-360；审批分支 :230-310；resumable :349-355；后台对账/workspace sweep :500+ | 已核实（本会话） |
| [8] | Kiana `crates/kiana-session/src/approval_broker.rs` | `APPROVAL_EXECUTION_CUSTOM_TYPE` :29；`fold_approvals` :218；`ExecutionFacts` :287；`fold_executions` :297 | 已核实（本会话） |
| [9] | Kiana `crates/kiana-session/src/subagent/work_store.rs` | `terminal_result` :879；`WorkLifecycle` :912-970；`tip_run` :1075-1090；`WorkRecoveryReport` :1128-1139 | 已核实（本会话） |
| [10] | Kiana replay 与审批标记 | `agent_session/recovery_api.rs:15-75`；`agent_session/approval.rs:81-85`；`tests/replay_marker.rs`；`tests/approval_recovery.rs` | 已核实（本会话） |
| [11] | Kiana 后台 journal/sweep | `background/journal.rs:100-200`；`background/mod.rs:980-1060` | 已核实（本会话） |
| [12] | Kiana 文件 checkpoint | `checkpoint/mod.rs:67,371`；`checkpoint/ledger.rs` | 已核实（本会话） |
| [13] | Kiana Work 上下文 checkpoint | `crates/kiana-session/src/work_context.rs:104-123,198-215` | 已核实（本会话） |
| [14] | Kiana `resume_work` | `crates/kiana-session/src/agent_session/subagent.rs:504-760` | 已核实（本会话） |
| [15] | Kiana 恢复调用顺序 | `agent_session/core_init.rs:65-80`；`sdk.rs:872-900` | 已核实（本会话） |
| [16] | Kiana E2E 与集成硬化状态 | `crates/kiana-coding-agent/tests/product_e2e.rs:13-14`；`docs/implementation/kiana-v1/INTEGRATION-HARDENING.md:37,43,246-247` | 已核实（本会话） |
| [17] | Kiana 审批执行协议 | `crates/kiana-session/src/subagent/runtime.rs:1140-1300` | 已核实（本会话） |
| [18] | Kiana 用户设计文档 | `Kiana_Work_设计想法总览.md` §3 行 40、§4 行 48-51；`Kiana_Work_对话记录.md` W-05/G3（行 310/328/346）与 2026-11-25 综合（行 2580-2655） | 已核实（本会话读取） |
| [19] | Claude Code 消息修复与恢复（本地参考） | `reference_project/ClaudeCode/src/utils/messages.ts:2795-2835`；`src/utils/conversationRecovery.ts:196-245` | 已核实（本会话抽查） |
| [20] | DBOS 恢复重新入队（本地参考） | `reference_project/dbos-transact-py/dbos/_recovery.py:14-27` | 已核实（本会话抽查） |
| [21] | DBOS durable workflows 文档/论文 | workflow≈Run、step 输出持久化、原子 dequeue 重新入队、max recovery attempts → dead letter | 已核实（调研核查；修正：持久化的是 workflow 输入与 step 输出，不是「每步输入输出」） |
| [22] | Temporal Retry Policy 文档 | initial 1s、coefficient 2.0、max interval 100×、默认不限次数、`nonRetryableErrorTypes`；Activity at-least-once + heartbeat | 已核实（调研核查） |
| [23] | Azure Durable Functions 文档 | orchestrator 确定性约束、时间/随机/IO 放 activity、版本化 | 已核实（调研核查；locator 以官方「Durable Functions overview/code constraints」页为准） |
| [24] | MAST（arXiv:2503.13657） | 3 类 14 模式；v3：step repetition 15.7%、reasoning-action mismatch 13.2%、unaware termination 12.4%、disobey spec 11.8%、前三合计 41.3% | 已核实（调研核查；数字按 v3 修正） |
| [25] | TRAIL（轨迹级问题定位研究） | 148 条轨迹；最佳联合定位约 11% | 已核实（调研核查；作者归属已修正） |
| [26] | Who&When | agent 级 53.5%、step 级 14.2%；并非首个系统研究 | 修正 |
| [27] | Valmeekam 等 self-critique 研究 | 自评 55% vs 仅生成 40% vs 外部可靠验证器 88% | 修正（旧「自评更差」口径不采用） |
| [28] | τ-bench | retail pass^1 61.2%，pass^8 <25% | 已核实（调研核查） |
| [29] | Thinking Machines, *Defeating Nondeterminism in LLM Inference* | temperature 0 仍有 80/1000 不同输出；分歧 token 103；batch-invariant kernel 的代价 | 已核实（调研核查） |
| [30] | Google SRE Book | 每请求 ≤3 次尝试、重试流量 <10%、只在失败层上一层重试、最坏约 3× | 已核实（调研核查） |
| [31] | AWS Builders' Library | 重试/退避/抖动；5 层 × 3 = 243× | 已核实（调研核查） |
| [32] | Stripe Idempotency-Key 文档 | key ≤255、≥24h、同 key 不同参数报错、GET/DELETE 不受影响 | 已核实（调研核查；页面无日期，不写日期） |
| [33] | Sagas（Garcia-Molina & Salem, SIGMOD 1987） | 语义补偿、部分完成可见、补偿可能失败 | 已核实（调研核查） |
| [34] | ARIES（Mohan 等, ACM TODS 1992） | redo-all-then-undo-losers，CLR | 修正（redo 也包含 loser 的更新） |
| [35] | TxFlash（SIGMOD 2015） | 约 95% 单页事务；BPCC 每页 28 字节 | 修正（口径） |
| [36] | Kafka exactly-once 博客 | 2017；exactly-once 只在 Kafka 内部 | 修正（年份 2017） |
| [37] | Tyler Treat, *You Cannot Have Exactly-Once Delivery* | 2015-03-25；至少一次 + 幂等 | 修正（日期） |
| [38] | AutoGPT 崩溃一致性测试 | 第 N 次写后 `os._exit(9)`，断言无残留 | 已核实（调研核查） |
| [39] | CrashMonkey | 黑盒有界崩溃测试；328 workloads 约 12 分钟；UT Systems and Storage Lab | 修正（实验室归属） |
| [40] | FoundationDB Simulation | 单线程确定性模拟、虚拟时钟、故障注入、夜间长跑 | 已核实（调研核查） |
| [41] | Gemini CLI checkpointing | shadow git；`/restore` 重新提议原 tool call，需确认 | 已核实（调研核查） |
| [42] | LangGraph persistence | thread/checkpoint、namespace 隔离 | 已核实（调研核查） |
| [43] | Microsoft Agent Framework checkpointing | checkpoint 绑定 response snapshot 到精确 checkpoint ID；优先较早边界 | 已核实（调研核查） |
| [44] | open-swe 恢复提案 | retry/defer/pause/escalate/except_tests；pending/applying/applied/escalated/superseded；stale superseded | 已核实（调研核查） |
| [45] | A2A 协议 | 终态任务不可变、SubscribeToTask、jti/timestamp 去重 | 已核实（调研核查） |
| [46] | Goose | 外部 success checks；kickoff attempts | 已核实（调研核查） |
| [47] | Claude Code 529 重试常量 | DEFAULT_MAX_RETRIES=10、MAX_529_RETRIES=3、5 分钟持久退避、30s heartbeat、仅前台 | 已核实（调研核查） |
| [48] | OpenHands 恢复成本 | 358 事件下 32.1ms | 修正（不是 <20ms） |
| [49] | Kiana 对话记录中的恢复相关工作项 | W-05/G3（:310/:328/:346）；2026-11-25 综合（:2580-2655） | 已核实（本会话 grep/读取） |
| [50] | Kiana `work_api.rs` 的关闭路径 | `crates/kiana-session/src/agent_session/work_api.rs:450-495` | 已核实（本会话） |

### 附录：未核实（不作为决策依据）

| # | 条目 | 为什么未核实 | 使用限制 |
|---|---|---|---|
| U1 | ChatGPT Work / Grok / dot 的恢复机制 | 无官方机制文档，只有界面观察 | 不进入对比表，不支撑 D1–D10 |
| U2 | 「审批事实 / Work 账本 / transcript」三源不一致收敛的直接研究 | 调研未找到直接研究 | D1 的冲突规则是设计判断，靠 F 矩阵验证 |
| U3 | 厂商内部完整恢复策略（如 Claude Code 的全文恢复算法） | 未公开；只能看到本地参考实现的片段 [19] | 只借鉴可观察机制，不推断未公开行为 |
