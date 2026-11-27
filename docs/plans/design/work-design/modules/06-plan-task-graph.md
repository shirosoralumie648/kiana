# 06 计划与任务图（Plan & Task Graph）

> 模块 id：`plan-task-graph`。本文是设计裁决，不是实现报告；代码现状只作为差距证据。
>
> 输入：`Kiana_Work_设计想法总览.md`、`Kiana_Work_对话记录.md`、`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`、`crates/kiana-session` 现有 Work/验收/上下文代码，以及本模块调研材料（见参考文献）。与 `05-pm-orchestrator.md`、`07-worker-delegation.md` 的接口按同名字段对齐。
>
> 三条总立场：
>
> 1. **计划是 Work 的持久决策记录，不是每轮重新拼的提示词。** 计划修订不可变、可审计、可被验收绑定。
> 2. **计划图只描述交付物、依赖与约束，不描述谁执行、何时执行。** 派工归 `work-scheduler`，语义决策归 `pm-orchestrator`。
> 3. **状态可以投影，接受不能投影。** 进度视图是确定性派生；`Accepted` 只能由独立验收写入，Worker 回执最多到 `Submitted`。

## 职责与边界

### 本模块负责

| 能力 | 内容 |
|---|---|
| 计划模型 | 定义 `PlanRevision`、`PlanTask`、四类边、任务契约、尝试记录、预算与优先级 |
| 版本化 | 完整快照式修订、追加不可变、`graph_rev` CAS、`graph_hash`、schema 版本与迁移 |
| 校验 | 提交/修订前的确定性校验：唯一 id、无环、依赖在计划内、验收可解析、写冲突、深度/扇出/预算上限 |
| 状态 | 节点状态机、尝试与回执的记录边界、`blocked` 派生、终态不可变、`Superseded`/`Stale` |
| 前沿 | 计算 `frontier`（就绪集）、运行中集合、阻塞原因、可并行准入候选 |
| 影响集 | 计划修订、事实/证据/接口/环境变化后，哪些任务与验收需要重做；哪些可复用 |
| 进度 | 确定性的 `ProgressView`、结构化无进展信号、`ReplanTrigger` |
| 计划投影 | 给 PM 的短计划视图；给父级的 Sub-PM 汇总（不含 transcript） |
| 审批绑定 | 用户批准的 Markdown 计划绑定到 `graph_rev + graph_hash`，不成为第二权威 |

### 本模块不负责

| 事项 | 归属 | 本模块的边界 |
|---|---|---|
| 下一步做什么、是否重规划、是否换 Worker、是否停 | `pm-orchestrator` | 只提供 `PlanView`、`ImpactReport`、`ReplanTrigger`；不代替 PM 做语义决策 |
| Run 的持久化、恢复、对账、`activeRunId` | `work-ledger` / recovery | 只记录 `attempt → run_id` 引用；不改 Run 状态 |
| 验收判定与写 `Accepted` | `acceptance-gate` | 提供验收标准与产物版本绑定；拒绝其他写入者 |
| 派谁、何时派、并发准入 | `work-scheduler` | 只计算 `frontier`/并行候选/写冲突；不启动执行 |
| 组装上下文、压缩、摘取 | Context Builder / fact store | 只产出有界 `PlanProjection`；不拼接 prompt |
| 事实存储与检索 | fact store / memory / RAG | 只消费 `EvidenceRef` 与 `SourceFingerprint`；不判定记忆候选为真 |
| 代码合并、隔离工作区 | worker-runtime / isolation | 只声明写集与合并节点；不做实际 merge |

### 关键问题速答

| 问题 | 裁决 | 决策 |
|---|---|---|
| Q1 计划是持久对象还是每轮视图？归 Work header 还是单独权威？ | 持久、版本化、追加不可变的计划修订；header 只存每份计划的 tip 指针与可变运行时摘要；计划体在同一 `kiana.work_records` 文档追加 | D1、D2、D15 |
| Q2 Task 与 Run 的基数？ | Task 是稳定交付物；Attempt 是连接记录；一个 Task 可多次 Attempt，一个 Run 可承载多个 Attempt；Attempt 固定到创建它的修订 | D3、D7 |
| Q3 并行接口如何冻结，合并点如何验收，写冲突如何表达？ | 数据/契约/顺序/写冲突四类边；接口哈希冻结；Merge 节点在组合版本上验收；写集相交默认串行 | D4、D10 |
| Q4 计划修订后的影响集？ | 反向数据/契约闭包 + 产物指纹早停；未知读集 fail-closed 标 `Unknown`，不得保持 `Accepted` | D5、D6、D8 |
| Q5 如何检测空转，触发重规划/换人/升级？ | runtime 结构化信号 + 滞回；PM 只做语义解释；与单 Run 的 LoopGuard 分离 | D11 |
| Q6 Sub-PM 计划对父级可见多少？ | 默认只看汇总、出口契约、证据指针、未决义务与预算；下钻按 locator 且审计；最多一层 | D13 |
| Q7 如何避免过度分解与“看似并行实则串行”？ | 粗粒度默认、按需展开、深度/节点上限；并行需独立验收 + 写集不相交 + 接口冻结 + 收益大于协调成本 | D9、D10、D14 |

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的方向

> 口径：只把《设计想法总览》§1 中明确标注为用户方向的内容算“用户提出”；§3 是综合整理、§4 是历史规格/工程建议、§6 是建议的证伪方案，均单列，不冒充用户原话。

| 想法 | 来源 | 本模块如何落地 |
|---|---|---|
| Work Agent 像 PM，只思考和指挥；自己决定需要多少员工，复杂项目可设 Sub-PM | 总览 §1（PM/Worker 分工、动态用人）；对话记录 04:29、04:36 | 计划只提供节点/前沿/预算与并行候选；派工由 PM + scheduler 决定；Sub-PM 作为一级子计划节点 |
| 对话体验不变，内部按 Work 动态组装上下文，只取相关信息、剔除不相关信息 | 总览 §1（对话体验不变、上下文构建） | `PlanProjection` + `ProgressView` 有界、只含 `Current` 事实、包含最新失败与未知项 |
| 事实复用要又准又快，借助版本控制或同类机制，避免每轮重查 | 总览 §1（事实复用要又准又快）；对话记录 04:45 | `SourceFingerprint` 含 head、dirty/untracked、config、env、model；`EvidenceRef.status` 三态；影响集按指纹判定。三态细节属 §4 工程建议，见下 |
| 评测用同一 DeepSeek、相同仓库快照和相同验收，比较单 Agent / PM+单 Worker / PM+按需并行 | 总览 §2（评测提议）、§6（建议方案） | 评测设计按此三臂；另加影响集/空转检测的确定性基准（见“验证与评测”） |

### 用户方向在工程上的细化（§3 综合整理与 §4 建议，不等于用户逐条拍板）

| 细化 | 来源 | 本模块如何落地 |
|---|---|---|
| Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项 | 总览 §3 | `AttemptReceipt` 只接收这四类有界字段；不接收 transcript；证据进入 `EvidenceRef` |
| 组合工作即使 Git 无冲突也要在组合版本上验收；旧 Run 晚到只作历史 | 总览 §3、§4 | Merge 节点强制组合版本验收；迟到 Attempt 只记历史，不覆盖当前 |

### 调研新增（不是用户原话）

- 计划的三分表示：`PlanDocument`（审批文档）/ `PlanGraph`（执行权威）/ `ProgressView`（派生视图）。
- 四类边与“只有数据/契约边传播失效”的区分。
- 影响集的反向闭包 + 产物指纹早停 + 未知读集 fail-closed。
- `Stale` 状态与 `Accepted` 可被失效、但历史验收记录不改写。
- 结构化无进展账本、滞回与一次性触发；与 LoopGuard 分离。
- `PlanDelta`（PM 提交）到完整快照修订（落盘）的两层协议。
- 修订预算、强制接受（force-accept）但永不绕过 validator。
- 并行准入规则：独立验收、写集不相交、接口冻结、收益大于成本。
- 关键路径与预算降级策略。
- Sub-PM 汇总投影与“出口契约 + 未决义务”返回格式。
- 计划 schema 版本、`graph_hash`、字节稳定 golden 与迁移回滚。

### 历史规格/工程建议（不是用户原话，不能当作用户授权）

- 单一可写 Work owner、fork 复制、审批前后同一 Run、显式 focus：来自 `WORK-DOMAIN-MODEL.md` 与历史 V1.1 裁决，本模块遵守，但不重新裁定所有权。
- “提交≠验收；验收绑定受检产物版本；组合工作在组合版本上验收；旧 Run 晚到只作历史”：来自总览 §4“独立验收的实现建议”与历史 V1.1 裁决；本模块把它落为 `AcceptanceBinding`，但不声称这是用户本轮新指令。
- “一个 Work 最多一个非终态 Run 与动态组队有接缝；可先让顶层 Run 管多个子任务尝试”：来自总览 §4 工程建议；本模块采用串行 Attempt，但不自行放宽 `activeRunId`。
- “先做 PM+单 Worker 闭环，再并行/Sub-PM”：来自总览 §4“产品可靠性的实现建议”与 §6；本模块的 P0–P6 切片按此顺序，并行与 Sub-PM 是独立门槛。
- “事实分当前/历史/未知、Git 只锚定已提交版本、未提交/配置/环境也参与核对”：来自总览 §4“事实保鲜的实现建议”；本模块将其落为 `SourceFingerprint` 与 `EvidenceRef.status`，但不是用户逐条原话。
- “PM 工具面只有有界 `evidence.read` 与编排动作”“PM 不写 `Accepted`”来自 `05-pm-orchestrator.md` 的模块设计，与本模块的写入权限边界一致。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code tasks（`tasks.ts`） | 任务有 `status/owner/blocks/blockedBy`，`.highwatermark` 保存 id；claim 时检查 `already_claimed`、`blocked`，并用锁原子领取 | 稳定的任务 id、原子 claim、blocked 是在领取时计算而非持久标志 | 任务状态是会话级文件，不是 Work 级可恢复权威；没有计划修订、证据版本、验收绑定 [R13] |
| Codex plan mode / `update_plan` | 审批对象是完整计划文档；批准后在新线程注入；`update_plan` 只是 checklist，与 plan mode 明确区分；fallback 有 10k token / 32 个 chunk 上限 | 计划文档与执行清单分离；新线程只带完整计划，不带旧 transcript；对注入设硬上限 | 计划文档仍是自由 Markdown，不是可校验 DAG；没有 Work 级依赖失效 [R15] |
| deer-flow batch subagents | `depends_on` 只允许指向同批任务；用 `TopologicalSorter` 检测环；默认 `max_running_items=3`、`max_attempts=3`、lease 120s | 小默认并发、同批依赖校验、拓扑排序、租约与重试上限 | 批次生命周期短；依赖只表达“先后”，不区分数据/契约/写冲突；不处理跨轮计划修订 [R12] |
| open-swe | `launch_worker` 以 `tool_call_id` 幂等；重复启动返回既有 worker；worker 首次运行用 grant 换 run token | 尝试幂等键、重复投递不产生第二个 Worker、最小授权交接 | 面向云端 issue→PR 流程，计划结构弱；不能直接给出通用 DAG 模型 [R24] |
| A2A Task | Task 有状态机；终态不可重启，后续细化开新 Task 并用 `referenceTaskIds`；`contextId` 分组；产物按 `artifactId` 链式跟踪版本 | 终态不可变、引用而非覆盖、产物版本链、上下文分组 | Task 是协议对象，不是 Work 内部计划；没有预算/关键路径/写冲突；PlanTask 与 A2A Task 不是同一层 [R9][R10] |
| Mastra workflows | workflow 用 JSON 定义；运行有 snapshot；代码变化后拒绝从旧 snapshot 恢复（divergence guard） | 序列化定义 + 快照 + 版本不一致拒绝恢复；计划 schema 升级要显式 | 工作流是预先编排，不是 LLM 动态重规划；没有事实失效与验收绑定 [R11] |
| Temporal / DBOS | Temporal 用事件历史 + 确定性 replay + versioning；DBOS 用 step checkpoint、幂等键、恢复时 step 只执行一次 | 追加事件、确定性投影、step 幂等、恢复不重放副作用 | 通用工作流引擎不提供“计划正确性”与“产物验收”；事件历史不能替代计划图 [R7][R8] |
| Magentic-One | 维护 progress ledger，`stall_count` 有增减滞回；超过阈值触发 reset/replan | 结构化无进展计数、滞回、重置/重规划分层 | ledger 是任务级自然语言/计数混合，不是 DAG；阈值是启发式；不能直接用于证据失效 [R22] |
| gpt-researcher 多 Agent | 计划由 planner 生成、人工反馈可触发修订；`max_plan_revisions=3`，超限 force-accept，避免递归上限崩溃 | 修订硬上限、超限可继续但显式降级、避免无限循环 | force-accept 只保证流程前进，不保证计划质量；面向研究报告，不是代码交付 [R23] |
| Manus `todo.md` | 用 todo 复述目标、保持注意力；不断重写 todo，而不是每轮重写全部上下文；保留最新失败 | 短而频繁的进度复述、保留失败证据、不隐藏错误 | todo 是叙述性文档，状态真伪靠模型；不适合作为验收权威 [R16] |
| Anthropic 多 Agent 研究系统 | Orchestrator 分解、Subagent 执行、最后汇总；约 15x token；3–5 个并行；编码任务不适合 | 明确分工、详细任务说明、并行上限、成本核算 | 研究型搜索任务与编码/长跑工作不同；同步 subagent、lead 不能中途 steer；不能照搬 [R17] |
| Cognition “Don't Build Multi-Agents” | 默认单线程；多 Agent 会丢隐式决策、产生冲突约定；需要共享完整 trace | 默认串行；接口/约定冲突是核心风险；决策要显式传递 | 结论偏保守，不否定有冻结接口与独立验收的受控并行；不能作为“永不多 Agent”的绝对规则 [R18] |
| Bazel Skyframe / rustc / Nx / Nextflow | 声明依赖、反向闭包、全有或全无失效 + change pruning；red/green 与 try-mark-green；Nx 的 `dependsOn` 只排序、项目图传播数据变化；Nextflow 用输入/脚本/环境/容器哈希缓存 | 依赖声明、反向影响、指纹早停、环境/配置入哈希、只重算受影响节点 | 构建系统假设依赖声明完整；LLM 任务常有隐式依赖；mtime/文件大小不可靠；缓存正确性不等于交付正确 [R1][R2][R3][R4][R5] |
| LLMCompiler / ReWOO / Plan-and-Act / ADaPT | 计划器生成 DAG/变量占位计划，执行器填值；失败后重规划；ADaPT 在失败时递归分解 | 计划与执行分离、依赖占位、按需展开、失败驱动分解 | 计划器质量有限；变量占位不等于接口契约；多数评测是短程任务；没有 Work 级持久化与验收 [R19][R20][R21][R28] |

## 研究证据（支持 / 反面，分开列）

### 支持

- **依赖图 + 局部失效是成熟机制。** Skyframe 声明依赖、反向传递闭包、全有或全无失效，再做 change pruning；rustc 用 red/green 与 try-mark-green 避免重复重算；Nx 区分“只排序”的 `dependsOn` 与传播数据变化的项目图；Nextflow 把脚本、环境、容器、输入元数据纳入缓存键。这支持“计划任务要有数据边、接口边、指纹早停”，而不是每次全量重跑。[R1][R2][R3][R4][R5]
- **计划与执行分离、外部校验优于模型自评。** LLMCompiler 让 planner 产出带 `$n` 依赖占位的任务 DAG，再调度就绪任务；ReWOO 用变量占位把计划与观察解耦；Plan-and-Act 分离 Planner/Executor；LLM-Modulo 明确让外部验证器判定计划正确性。这支持 `PlanGraph` 与 `PlanDocument` 分离、validator 独立于 PM。[R19][R20][R21][R31]
- **终态不可变与幂等尝试是可靠系统的共同点。** A2A 终态 Task 不可重启，细化必须新 Task + `referenceTaskIds`；open-swe 的 `launch_worker` 按 `tool_call_id` 幂等；DBOS 的 step 在恢复时只执行一次；Temporal 用事件历史与确定性 replay。这支持 Attempt 幂等键、终态不可变、迟到结果只作为历史。[R7][R8][R9][R24]
- **进度复述与无进展检测有效，但必须是结构化/确定的。** Manus 用 todo 复述目标并保留失败；Magentic-One 用 progress ledger 与 `stall_count` 滞回触发 reset/replan；AgentBoard 把 progress rate 作为独立指标，说明“能推进”与“最终成功”不是一回事。这支持独立的 `ProgressView` 与无进展信号。[R16][R22][R26]
- **适度分解与按需展开优于一次性穷举。** ADaPT 在执行失败时递归分解，而不是一开始展开全部；Plan-and-Act 的 planner 在合成计划上训练，说明计划能力本身需要专门优化；Agent Scaling 把任务可分解性作为多 Agent 收益的关键条件。这支持“粗粒度默认 + 按需展开 + 深度上限”。[R21][R27][R28]
- **简单、确定的上下文处理往往不输 LLM 摘要。** The Complexity Trap 的实验显示，observation masking 与 LLM 摘要效果相当或更好，且更省；Manus 也强调保留最新失败、不要只留摘要。这支持进度视图用确定性投影，而不是每轮 LLM 总结。[R16][R32]

### 反面

- **LLM 的计划能力本身是瓶颈。** 规划能力评测报告 GPT-4 在其 Blocksworld 设置成功率约 12%；PlanBench 与后续批评指出，模型生成的计划经常不可执行，且自评不能可靠修正。结构合法的 DAG 不等于计划正确。[R30][R35]
- **多 Agent 在编码任务上不稳定的正收益。** Agent Scaling 报告 SWE-bench Verified 上集中式多 Agent 50.6% 对单 Agent 52.2%，Terminal-Bench 27.8% 对 34.4%；作者还指出收益取决于任务结构与协调开销，87% 的留出配置可由任务基础能力解释。Anthropic 也报告多 Agent 研究系统约 15x token，且编码任务不适合。默认并行没有依据。[R17][R27]
- **协调会丢隐式决策、制造接口冲突。** Cognition 指出多 Agent 若不共享完整 trace，会各自做互相冲突的隐含决定；子 Agent 只返回最终报告时，父级看不到中间决策。这正是计划图要显式记录“接口/契约/决策”的原因，但也说明并行本身有代价。[R18]
- **计划/进度工件不能保证真实。** MAST 的失败分类包含 step repetition、reasoning-action mismatch、verification failure；AgentBoard 的 progress rate 与最终成功率分离。todo 打勾、计划文件存在、模型说“完成”都不能当验收。[R25][R26]
- **强制接受与修订上限只能防死循环，不能提升质量。** gpt-researcher 在超过 `max_plan_revisions` 后 force-accept，避免递归上限崩溃，但接受的是当前计划而非最优计划；Mastra 的 divergence guard 直接拒绝旧快照恢复。修订预算必须与“显式降级/用户可见”绑定。[R11][R23]
- **失效范围容易被低估。** Build Systems à la Carte 明确指出缓存/增量正确性依赖依赖声明完整；Skyframe 虽支持动态依赖发现，但并非所有读取都可追踪；Concord 的实验只覆盖工具观察在文件改变后的更新，明确不覆盖全部派生事实与旧决策。影响集必须对未知 fail-closed。[R1][R2][R33]
- **并行可能是“看起来并行、实际串行”。** Agent Scaling 指出顺序依赖任务会抵消多 Agent 收益；deer-flow 默认只允许 3 个并发；Cognition 默认单线程。没有独立交付物与冻结接口时，并行只会增加协调与 token。[R12][R18][R27]
- **摘要/隐藏失败会伤害任务成功。** The Complexity Trap 的结论不能被读成“只给摘要更好”；Manus 明确保留最新失败。进度视图必须包含失败、未知与阻塞，而不只是“已完成 N 项”。[R16][R32]
- **语义验收依赖 LLM judge 会有偏差。** LLM-as-judge 存在位置偏差、冗长偏差，微调只能缓解不能消除；因此验收优先确定性检查，语义判断只作为独立 review gate 的输入，不作为唯一 `Accepted` 依据。[R36]

## 设计决策（D1, D2...）

### D1 计划是 Work 下的持久、版本化、追加不可变的修订对象

- **决策**：每份计划用稳定 `PlanId` 标识；每次修改产生新的完整 `PlanRevision`，旧修订不可变、可检索；`WorkHeader` 只保存每份计划的 tip 指针（`graph_rev`、`graph_hash`、`revision_no`、审批状态）和可变运行时摘要。计划体追加在同一 `kiana.work_records` 文档（v3），不另建 WorkStore。
- **理由**：计划必须跨轮、跨重启、跨迟到结果存在；只有不可变修订才能把验收、尝试、证据固定到具体版本。Work header 是 Work 状态的唯一权威，计划 tip 属于 Work 状态；把完整历史放进独立数据库会破坏单权威与事务性。Temporal/DBOS 的追加事件与 A2A 的终态不可变都支持这一结构。
- **依据**：[R7][R8][R9][R37][R38]。
- **反面证据与应对**：计划文件/清单本身不保证真实（MAST 的验证失败与 step repetition [R25]）；文档膨胀与写放大。应对：修订预算与保留策略；`planTasks` 只存有界摘要（证据定位而非原始输出）；当单 Work 计划体超过阈值（如 1 MiB）再评估内容寻址 sidecar，但 v1 不为假设的规模提前拆库。反例不否定“持久对象”，只否定“把计划当真相”。
- **被否决的备选**：每轮从 transcript 重建计划（无法审计/固定版本）；把 Kiana `plan-mode` Markdown 当权威（它明确是展示产物 [R40]）；新建独立计划数据库或第二套 WorkStore（违反 `WORK-DOMAIN-MODEL.md` 的复用约束 [R37]）。

### D2 计划文档、计划图、进度视图三种表示分离

- **决策**：`PlanDocument` 是可选的决策完整叙述（用于用户审批与 PM 复盘）；`PlanGraph` 是结构化节点/边，执行权威；`ProgressView` 是从运行时状态确定性派生的短视图。审批绑定 `PlanDocument` 对应的 `graph_rev + graph_hash`，不产生第二套状态。计划 Markdown 由计划图渲染，不由模型另写一份。
- **理由**：Codex 把 plan mode 的完整文档与 `update_plan` checklist 明确分开，并在批准后把计划注入新线程；Kiana 的 `plan-mode` artifact 只是会话展示状态。结构化图可校验依赖/写冲突/验收，文档适合人类阅读；两者若各自维护必然漂移。
- **依据**：[R15][R16][R37][R40]。
- **反面证据与应对**：双表示漂移；叙述字段可能被模型用来绕过结构约束。应对：同一修订内生成、同一 `graph_hash` 绑定；`narrative` 有长度上限且不参与调度；任何执行语义只读结构化字段；UI 对比时同时展示两者。Codex 自身也把 plan 文档与 todo 工具分开，说明分离可行 [R15]。
- **被否决的备选**：只存 Markdown（无法可靠计算 DAG/影响集）；只存结构化图（人类无法审批/理解）；每轮让 LLM 生成“计划摘要”作为第三权威（见 D12 的反面证据）。

### D3 Task 是稳定交付物，Attempt 是连接记录，Run 是执行事实；三者不是 1:1

- **决策**：`TaskId` 在计划内稳定，代表一个可独立验收的交付物/检查点；`Attempt` 是 `(task_instance, attempt_epoch)` 的执行记录，引用 `contract_id`、`run_id`、回执与产物指纹。一个 Task 可多次 Attempt；一个 Run 可承载多个 Attempt（v1 同一顶层 Run 内的子任务尝试）。`TaskInstance` 的身份是 `(plan_id, task_id, definition_hash)`；定义不变的跨修订复用运行时，定义变化则产生新实例，旧实例保留为历史。`Accepted` 实例终态不可变；重做必须新 Attempt 或新修订实例。
- **理由**：重试、崩溃恢复、迟到结果、A/B 方案比较都要求“任务”与“一次执行”分离；A2A 的终态不可变与 `referenceTaskIds`、open-swe 的幂等 launch、Kiana 现有的 `Run` 记录都支持“任务身份稳定、执行尝试可重复”。Kiana 当前“一个 Work 最多一个非终态 Run”是调度约束，不是任务图约束；计划模块不假设 1:1，但 v1 不自行放宽它。
- **依据**：[R9][R24][R7][R37][R38][R44]。
- **反面证据与应对**：Kiana 目前 `activeRunId` 唯一，跨 Work 并行未实现 [R37][R38]；如果把多 Attempt 误当成多并发 Run，会破坏现有 CAS。应对：v1 明确规定 Attempt 串行、可共享同一 Run；`PlanTaskState` 只记录 `run_id` 引用，不创建 Run；并行需要 scheduler/ledger 的独立变更与门槛。另一个风险是实例膨胀；用 `definition_hash` 去重复用，旧实例只保留有界摘要。
- **被否决的备选**：1 Task = 1 Run（重试就得改任务身份）；从 Run 反向生成计划节点（无法表达未执行/被取消的交付物）；让 Run 持有任务状态（破坏 header 权威与跨 Run 连续性）。

### D4 计划边分四类：数据、契约、顺序、写冲突；只有数据/契约边传播失效

- **决策**：
  - `Data { from: SlotRef, to, slot }`：下游消费上游产物槽位；传播失效。
  - `Contract { interface_id, hash, to }`：下游依赖冻结接口；接口哈希变化传播失效。
  - `Order { before, after, reason }`：只排序/审批门，不传播数据失效。
  - `WriteConflict { a, b, scope }`：调度互斥约束，不传播失效；可用 Order 边串行化。
  每条数据边必须声明 `slot`；每个产物槽位有名称与 schema/期望；接口必须有 `version_hash` 与 owner。
- **理由**：Nx 明确指出 `dependsOn` 只排序，数据变化通过项目图/输入传播；Bazel 的依赖声明与 PROV-O 的 `used/wasDerivedFrom` 都要求区分“数据来源”与“执行先后”；Cognition 的接口/约定冲突说明“隐式决策”必须显式化。用户也要求并行分支的接口契约与写冲突可表达。
- **依据**：[R4][R1][R6][R18][R45]。
- **反面证据与应对**：LLM 常漏声明隐式依赖（读了一个文件却不说）；只靠声明会低估失效范围。应对：计划节点必须有 `read_set`/`write_set`；运行时从回执记录 `observed_reads`；未知读集在影响集中标 `Unknown` 并 fail-closed（D5）。写冲突也可能动态出现：执行中发现未声明的写入 → 升级为冲突/串行，不允许静默并行。
- **被否决的备选**：单一 `depends_on`（无法区分排序与数据，导致全图重算或漏算）；所有边都传播失效（顺序边会把无关分支拖红）；假设共享文件系统/Git 无冲突即可并行（用户明确要求组合验收 [R45]）。

### D5 影响集 = 反向数据/契约闭包 + 产物指纹早停 + 未知读集 fail-closed

- **决策**：给定变化集合（证据/产物/接口/任务定义/环境/目标/验收），计算：
  1. 直接种子：使用该证据/产物的任务、接口变化的下游、定义或验收变化的任务实例；
  2. 沿 `Data` 与 `Contract` 反向（从消费者到生产者）闭包；`Order` 与 `WriteConflict` 不传播；
  3. 按拓扑序重算每个受影响任务的输入指纹；若新指纹等于该任务已接受产物的输入指纹，且输出指纹未变，则保留绿色并停止向下游传播（change pruning）；
  4. 无法确定读集、或证据无版本、或接口无哈希时，标 `Unknown`；`Unknown` 不得保持 `Accepted`，必须重新验证。
  产物输出：`ImpactReport { must_reverify, reusable, unknown, stale_acceptances, blocked_frontier, reasons }`。
- **理由**：Skyframe 的反向闭包 + change pruning、rustc 的 red/green、Nextflow 的输入/环境哈希、Nx 的受影响项目传播都支持这一算法；Concord 的局限与 Build Systems à la Carte 的“依赖必须完整”提醒必须对未知保守。
- **依据**：[R1][R2][R3][R4][R5][R33]。
- **反面证据与应对**：动态依赖与未声明读取会漏（Skyframe 的 `env.getValue` 也只能覆盖部分 [R1]）；mtime/文件大小可被伪造或不足（Nextflow 用 mtime+size 仍是启发式 [R5]）；保守失效会增加 token。应对：把 `read_set`、实际 `observed_reads`、环境/配置/模型指纹都纳入；未知一律 `Unknown` 并重验；对“未变产物”做指纹早停以抵消过度失效；评测同时测 precision 与 recall。
- **被否决的备选**：让 LLM 判断“这次改动应该重做哪些任务”（不可复现、易漏）；只按 Git commit 失效（用户明确说未提交/新文件/配置/环境也算 [R45]）；全图重跑（成本不可接受，也无法解释）；只按文件 mtime（不可靠）。

### D6 证据带版本与三态；验收绑定到具体任务实例与产物版本

- **决策**：`EvidenceRef { evidence_id, artifact_id, artifact_version, locator, scope, source_fingerprint, observed_at_ms, status }`；`status ∈ Current | Historical | Unknown`。`Accepted` 必须带 `AcceptanceBinding { task_instance, definition_hash, revision, attempt_epoch, artifact_ids+versions, criteria_hash, verifier, report_id }`。旧证据可以保留为历史，但不能支持新产物版本的验收；同一路径新内容必须产生新 `artifact_version`（内容哈希）。
- **理由**：用户明确“提交 ≠ 验收”“验收绑定受检产物版本”“旧 Run 晚到只作历史”；A2A 用 `artifactId` 链跟踪产物变化，Nextflow 用内容/输入哈希，Kiana 现有 `WorkEvidence` 已有参数/输出 sha256。这样可避免“改了文件但沿用旧证据”的假完成。
- **依据**：[R9][R5][R24][R42][R45]。
- **反面证据与应对**：产物可能没有稳定 id（同一路径被覆盖）、证据 locator 会腐烂、语义验收无法完全确定性。应对：内容哈希优先；locator 每次验收重解析并记录；语义验收走独立 review gate 且必须引用具体 artifact version；不把“测试通过”扩大成“目标满足”。
- **被否决的备选**：只绑 Git commit（未提交/配置/环境不可见）；文件名 + 时间戳（可覆盖/不可复现）；Worker 自报“已验证”直接 `Accepted`（违反用户要求与 `05` 的 PI-2）。

### D7 节点状态机；`Accepted` 只由验收 gate 写，`blocked` 是派生，终态不可原地改

- **决策**：`PlanTaskState { Planned, Ready, Running, WaitingInput, Submitted, Accepted, Rejected, Failed, Cancelled, Stale, Superseded }`。
  - Worker/attempt 完成只写 `Submitted`；
  - `Accepted`/`Rejected` 只接受 `acceptance-gate` 的 verdict；
  - `blocked` 不持久化，由 `frontier` 计算并给原因；
  - `Accepted` 遇到证据/接口/定义变化 → 追加失效事件，状态投影为 `Stale`，旧 `AcceptanceBinding` 保留；
  - 计划修订删除/替换节点 → `Superseded { by_revision, by_task }`，不可复活旧实例；
  - `WaitingInput` 必须带结构化问题与需要谁回答；
  - 每个节点有固定的 `accountable`（交付责任人：PM/Sub-PM/人）；执行者由 scheduler 写入 `assigned`；owner 变化不改变 `TaskId`/`definition_hash`。
- **理由**：A2A 终态不可重启；Kiana Work 生命周期把 `Accepted` 放在 Verification Gate；Claude Code 的 blocked 在 claim 时计算、并有 already_claimed/already_resolved 检查；MAST 的验证失败与 step repetition 需要运行时拦截。状态机把“谁有权写”固化为 API，而不是靠 prompt。
- **依据**：[R9][R37][R42][R44][R13][R25][R47]。
- **反面证据与应对**：状态过多会增加实现复杂度；`Stale` 可能被误当 `Rejected`。应对：状态转移表固定，`Stale` 只表示“原验收不再适用”，不是质量判断；所有转移写事件；UI 用颜色区分“未验收/失效/失败”。`Unverified` 不映射为 `Accepted`，保持 `Submitted` 并显式标记，沿用 Kiana 的裁定 [R37]。
- **被否决的备选**：todo 勾选即完成；Worker 自己写 `Accepted`；把 `blocked` 存成布尔（会过期）；终态节点原地改状态（破坏审计与迟到结果语义）。

### D8 修订协议：PM 提交 `PlanDelta`，落盘为完整不可变快照；validator + 修订预算 + 显式降级

- **决策**：PM 调 `apply_plan_delta(work_uid, expected_graph_rev, delta)`；`delta` 只含增/删/改节点与边；模块在期望 `graph_rev` 上 CAS，先做 DAG/契约/预算/写冲突校验，再物化新的完整 `PlanRevision`（含 parent、schema_version、graph_hash），旧修订不变。修订预算默认 `max_revisions=8`；超限后只能“接受当前最新合法修订并标记 degraded”或升级用户，**不得绕过 validator**。审批标记与 `graph_hash` 绑定。
- **理由**：Codex 的审批对象是完整计划、批准后注入新线程；gpt-researcher 用 `max_plan_revisions=3` + force-accept 防死循环；Temporal 的事件历史与 Mastra 的快照/divergence guard 说明版本必须显式；PlanBench/LLM-Modulo 说明计划正确性要外部校验，不能靠模型自评。完整快照让每次验收/尝试都能指向确定版本。
- **依据**：[R15][R23][R7][R11][R30][R31][R35]。
- **反面证据与应对**：完整快照重复存储、diff 不直观；修订预算可能导致“为了继续而接受坏计划”；PM 可能提交语义等价但结构不同的计划刷版本。应对：存储按修订号保留 + 超阈值再评估 sidecar；`PlanDelta` 由 UI 渲染 diff；force-accept 只返回“当前合法修订 + degraded 标记”，不自动执行未审批的高风险变更；对无变化的 delta 拒绝（`NoOpRevision`）。修订上限是工程启发式，需评测校准。
- **被否决的备选**：原地 patch 计划（无历史、无法固定验收版本）；无限重规划（递归/成本失控）；让 PM 自己当 validator（自评不可靠 [R35]）；为省存储只保留最新版（迟到 Attempt 无法解析其创建时的计划）。

### D9 粗粒度默认、按需展开、深度与节点上限

- **决策**：初始计划只要求“可独立验收的交付物 + 检查点 + 接口/合并节点”，不预先展开所有子步骤；Task 有 `expansion: Coarse | Expanded { child_revision }`；失败/不确定时才展开。默认 `max_depth=2`（根计划 + 一级 Sub-PM）、`max_nodes=64`、`fanout_cap=6`；这些是可配置工程默认，不声称来自论文。超过上限 → validator 拒绝并建议合并/提升粒度。
- **理由**：ADaPT 在失败时递归分解，避免一开始全展开；Codex 对计划注入的 fallback 设 10k token 与 32 个 chunk 上限，超出则拒绝，说明长计划本身有成本；Plan-and-Act/Agent Scaling 说明分解能力与可分解性是收益前提；过度分解会让每个节点都需要上下文与验收，协调成本超过收益。
- **依据**：[R28][R15][R21][R27][R37][R45]。
- **反面证据与应对**：粗粒度可能低估依赖，导致后期大改；节点上限可能截断合法大项目。应对：允许“接口优先”的预计划（只定接口与依赖、不派工）；展开是新修订，不覆盖旧版本；上限触发的是“要求合并/升级”，不是静默丢弃；评测对比“预分解 vs 失败触发”两种策略。
- **被否决的备选**：一次性 WBS 全展开（token/维护成本高、早期错误扩散）；无限递归 Sub-PM（协调与上下文成本指数上升）；固定角色/固定层数模板（不适用于异构任务）。

### D10 并行准入：默认 1 个 Worker；只有独立可验收、写集不相交、接口冻结、收益大于协调成本才并行

- **决策**：`frontier` 只给候选；`admission` 由 scheduler 执行。并行条件全部满足才准入：
  1. 各任务有独立验收标准与独立产物，不共享 `Accepted` 绑定；
  2. 写集两两不相交（或通过 Order 边显式串行）；
  3. 所有跨分支接口已冻结（`Contract` 边的 hash 存在且未被修订）；
  4. 预计并行收益（关键路径缩短/交付时间）大于协调成本（额外 token、合并、审查）；
  5. 未超过 `max_running`（默认 3）、`fanout_cap` 与 Work 预算。
  `Merge` 节点必须显式声明输入与合并后的产物；验收在组合版本上执行，不以“各分支各自通过”替代。
- **理由**：Anthropic 报告 3–5 个 subagent 与约 15x token，并指出编码任务不适合；Agent Scaling 在 SWE-bench/Terminal-Bench 上多 Agent 不占优；Cognition 默认单线程；deer-flow 默认 3 个并发、3 次尝试；用户要求“按需并行”且组合版本验收。并行是例外，不是默认。
- **依据**：[R12][R17][R18][R19][R21][R27][R37][R45]。
- **反面证据与应对**：静态写集不完整，动态写入可能冲突；接口冻结会限制探索；并行可能只是“看起来并行”。应对：运行时记录 `observed_writes`，发现未声明写入即升级冲突并串行化；冻结接口只针对已承诺的跨分支边界，探索任务用只读/隔离工作区；评测记录实际并发度、关键路径缩短与合并失败率，而不只看耗时。
- **被否决的备选**：最大并行度优先；以“Git 无冲突”作为并行充分条件（用户明确组合验收 [R45]）；所有任务共享一个工作区；把并行写进 prompt 让模型自觉（不可验证）。

### D11 无进展检测：运行时结构化信号 + 滞回；PM 做语义判断，模块只发 typed trigger

- **决策**：每次批次结束（回执全部到达或超时）计算 `ProgressSignal { accepted_evidence_delta, frontier_advanced, repeated_failure_fingerprint, budget_burn_ratio, unknown_delta }`。连续无新 Accepted 证据且前沿不前进 → `stall_count += 1`；有新 Accepted 证据/前沿推进 → `stall_count -= 1`（下限 0），新证据则重置。默认 `max_stall_count=3`，超过时发一次 `ReplanTrigger::NoNewEvidence`（同一停滞段不重复发）。重复失败指纹、接口变化、预算耗尽、未知依赖分别发不同 trigger。**模块不自动重规划**；`pm-orchestrator` 决定 patch/expand/换 Worker/replan/escalate。单 Attempt 的循环检测归 worker-runtime 的 LoopGuard，不共用阈值。
- **理由**：Magentic-One 用 progress ledger 与 `stall_count` 增减滞回（实现默认 3，超过才触发）；MAST 的 step repetition 与 verification failure 需要运行时识别；AgentBoard 的 progress rate 与最终成功分离；Manus 保留最新失败，避免“看起来在推进”。Kiana 的 Work 级停滞与单 Run 循环是不同粒度，必须分开。
- **依据**：[R22][R25][R26][R16][R32][R37]。
- **反面证据与应对**：模型自评“我在推进”不可靠；阈值过低会 thrash，过高会空烧预算；不同任务的“进展”定义不同。应对：只用可核对的事实（Accepted 证据、前沿移动、失败指纹），不用 PM 自述；滞回与一次性触发；阈值可配置并在回放数据上校准；trigger 只是建议，PM 可带理由拒绝并记录。
- **被否决的备选**：用墙钟/最大 turn 当无进展（只能防超时，不能识别空转）；PM 每轮自报进度并据此重规划；第一次失败就 replan；把 Work 停滞与 Run LoopGuard 合并成一个计数器。

### D12 进度视图是确定性投影，每轮短复述，不用 LLM 总结

- **决策**：`ProgressView` 固定字段：`graph_rev`、状态计数、`frontier`（最多 K 项）、`running`、`blocked` 及原因、最近一次 Accepted 证据、最新失败/未知、预算、`stall_count`、打开的 trigger。由计划状态与回执确定性生成；上下文构建器按 token 预算裁剪，但**不可裁**：冻结验收、最新失败、当前版本、预算、待决问题。视图不写状态、不产生修订。
- **理由**：Manus 的 todo 复述有效但仍是模型文本；The Complexity Trap 表明简单 masking 不输 LLM 摘要；AgentBoard 显示 progress 是独立指标；Kiana PM 是短上下文决策器，需要稳定、可哈希的视图。确定性投影可测试、可回放，避免每次摘要漂移。
- **依据**：[R16][R32][R26][R41]。
- **反面证据与应对**：固定字段可能不够“讲故事”，用户可读性差；投影若漏字段会误导 PM。应对：UI 层可另做展示文案，但 PM 输入只用投影；投影有 golden 测试与字段清单；始终包含失败/未知，不隐藏；K 与 token 上限可配置。
- **被否决的备选**：每轮 LLM 生成进度摘要（漂移、成本、可能隐藏失败）；把完整计划 JSON 塞进上下文（token 爆炸）；只显示“已完成 N 项”（掩盖阻塞与未知）。

### D13 Sub-PM 默认只暴露汇总与出口契约；最多一层；父级按 locator 下钻，不读 transcript

- **决策**：Sub-PM 的计划是同一 Work 下的子 `PlanId`，父计划通过 `SubPlan` 节点引用，带 `DelegationScope` 与 `exit_contract`。父级默认只看到：子目标哈希、状态计数、前沿长度（≤3）、已接受产物及版本、未决义务/未知、预算使用、阻塞原因、最近回执摘要。`project_subplan(scope, detail)` 的 `detail=Summary|Contract|Drilldown`：`Drilldown` 需显式权限并审计，返回节点与证据 locator，不返回 transcript；子计划也不把父级完整上下文带入。Sub-PM 返回必须覆盖 `exit_contract` 与所有 open obligations，否则父级视为未 settle。v1 `max_depth=1`，Sub-PM 不能扩大写域/权限，不能自批 `Accepted`，不能再 spawn。
- **理由**：Claude Code subagent 只把最终报告返回主线程，主线程看不到中间步骤；Anthropic 也强调子 Agent 需要自包含 brief；Cognition 指出共享/不共享 trace 的取舍；MAST 的 information withholding 是失败模式。默认汇总 + 出口契约能在不灌 transcript 的前提下让父级复核，下钻保留可追责路径。
- **依据**：[R14][R17][R18][R25][R45]。
- **反面证据与应对**：父级可能看不到子计划的错误分解；子级可能隐瞒失败或只报好消息；出口契约可能写不全。应对：子级也运行同一套 no-progress/validator；父级可随机/按风险下钻并复核证据；出口契约要求列出未覆盖的验收项与未知项；父级验收绑定子级产物的实际版本，不信任“子 PM 已通过”。
- **被否决的备选**：父级读子级完整计划与 transcript（上下文爆炸、注意力稀释）；子级完全黑箱只交结果（无法复核分解与遗漏）；无限层 Sub-PM；子级自批 `Accepted`。

### D14 预算与关键路径：每节点预算 + 关键路径预留 + 降级而非无限重试

- **决策**：`TaskBudget { tokens, wall_ms, max_calls, max_attempts }`；计划模块计算关键路径（按期望 token/时长的最长路径）与总预算占用。默认预留 20% 给验证/合并/重试；当剩余预算低于关键路径剩余估算时，触发 `BudgetExhausted` 并给出降级动作：暂停非关键节点、减少 fanout、降低展开深度；不得静默超预算或无限重试。预算分配算法是本模块工程裁定；研究未给出 token 预算分配算法。
- **理由**：Kiana 现有预算只在 Run 级（`token_budget/timeout_seconds/max_calls`）[R44]，Work 级需要跨任务分配；Anthropic 的多 Agent token 成本与 deer-flow 的并发/尝试上限说明必须显式核算；用户要求预算受控。
- **依据**：[R17][R12][R37][R44]（分配算法本身为工程裁定，无直接研究依据）。
- **反面证据与应对**：期望成本估计不准；关键路径会随失败变化；过度预留浪费预算。应对：滚动估计（每次回执后重算）；预留比例可配置；预算不足时优先降级而非直接失败；评测记录“预算耗尽前是否有可交付产物”。
- **被否决的备选**：全局预算先到先得；只靠 Run 级预算；无限重试直到预算烧完；为并行平均分配预算（忽略关键路径）。

### D15 计划 schema 版本化、`graph_hash`、字节稳定与迁移回滚

- **决策**：计划 schema `PLAN_SCHEMA_VERSION=1`，Work 文档版本从 2 升到 3；所有计划 JSON 的规范化与哈希走 `kiana-json`（`stringify`/`sort_js_keys`/`format_js_number`）；`graph_hash = sha256(canonical(PlanRevision 去掉运行时字段))`；旧 v2 文档迁移时写 `plans:{}`、`planRevisions:{}`、`planTasks:{}`，备份 `works-v2.backup.json`，失败 fail-closed；旧二进制读 v3 拒绝并提示回滚。golden 测试固定字节与哈希。
- **理由**：Kiana 硬约束要求落盘/进模型/协议 JSON 字节稳定；Temporal 的 versioning 与 Mastra 的 divergence guard 说明版本不一致必须显式拒绝；`WORK-DOMAIN-MODEL.md` 已有 v1→v2 迁移/回滚先例。计划哈希必须与落盘字节一致，否则恢复/审批绑定会失效。
- **依据**：[R7][R11][R37][R38][R40]。
- **反面证据与应对**：v3 破坏旧二进制；完整快照让文档变大；`serde_json` 直写可能破坏字节稳定。应对：迁移前备份、fail-closed、旧版本拒绝并给回滚步骤；修订预算与保留策略；落地前核对 `work_store.rs` 现有的 `serde_json::to_value` 路径（`:169`、`:545`）是否在 durable 写入层统一走 `kiana-json`，并以 golden 测试锁死；若未统一，先修复写入路径再加计划字段。
- **被否决的备选**：独立计划数据库；直接用 `serde_json` 序列化计划；对未知 schema 懒解析/静默降级；不备份就迁移。

### D16 审批绑定到 `graph_hash` 与“审批信封”；信封外变更才需要重新审批

- **决策**：用户批准的计划绑定 `graph_rev + graph_hash`。审批信封包含：目标、硬约束、冻结验收标准、写域上限、预算上限、允许的接口。修订若只改变信封内的执行细节（拆分/重排/重试），PM 可继续执行并记录；一旦改变信封（目标、约束、验收、写域、预算上限、关键接口），必须生成新修订并重新审批，旧批准自动失效。审批只影响执行授权，不产生 `Accepted`；`Accepted` 仍由验收 gate 产生。
- **理由**：Codex 把批准的计划注入新线程，但计划本身可能因执行反馈变化；Kiana 的 plan-mode 是展示产物；用户要求审批前后同一 Run、不能静默改目标。把“审批”绑定到信封而不是每个节点，既避免审批疲劳，又防止 PM 用“微调”绕过用户授权。
- **依据**：[R15][R40][R37][R45]。
- **反面证据与应对**：信封定义过宽会让 PM 事实上无约束；过窄会导致频繁审批；用户可能不看 diff 就批准。应对：信封字段固定、UI 高亮 diff；所有信封内自主动作写审计事件；高风险动作（删除/大范围写/新增权限）强制重新审批；不把“批准”当成验收。
- **被否决的备选**：一次性批准整个 Work 生命周期（目标变化后仍沿用旧授权）；每个微修订都重新审批（审批疲劳，PM 会绕过）；完全无审批（Plan mode 失去意义）。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 说明：以下是语义草图，不是最终序列化格式。所有落盘字段必须能由 `kiana-json` 稳定编码；时间统一 `u64` 毫秒；map 用 `BTreeMap`；所有字符串有长度上限。

```rust
// ---------- 身份 ----------
pub struct PlanId(pub String);                 // Work 内稳定；root / sub:<task_id>
pub struct RevisionId(pub String);             // 内容哈希或 planId+revisionNo 的稳定 id
pub struct TaskId(pub String);                 // 计划内稳定；派工时复用为 DeliverableId 字符串
pub struct InterfaceId(pub String);
pub struct ArtifactId(pub String);
pub struct EvidenceId(pub String);
pub struct AttemptEpoch(pub u64);              // 与 07 的 attempt_epoch 对齐
pub struct RunId(pub String);

// 交付责任人与执行者分离：accountable 在 TaskSpec 中固定，assigned 由 scheduler 运行时写入。
pub enum OwnerRef {
    Pm { work_uid: String },
    SubPm { plan_id: PlanId },
    Human { id: String },
}

pub struct Assignment {
    pub worker_id: String,
    pub contract_id: String,                   // 与 07 的 ContractId 对齐
    pub assigned_at_ms: u64,
}

// ---------- 修订与任务 ----------
pub struct PlanRevision {
    pub schema_version: u32,                   // PLAN_SCHEMA_VERSION = 1
    pub plan_id: PlanId,
    pub work_uid: String,
    pub revision_no: u32,                      // 单调递增
    pub parent: Option<RevisionId>,            // 完整快照的链
    pub graph_hash: String,                    // canonical(去掉运行时字段) 的 sha256
    pub author: PlanAuthor,                    // Pm | SubPm { plan_id } | User
    pub created_at_ms: u64,
    pub objective_hash: String,                // 目标变化检测
    pub narrative: Option<BoundedText>,        // 可选、审批用；不参与调度
    pub nodes: BTreeMap<TaskId, TaskSpec>,
    pub edges: Vec<PlanEdge>,                  // 哈希前按稳定顺序排序
    pub policies: PlanPolicies,
    pub approved: Option<ApprovalBinding>,     // graph_hash + envelope_hash + approved_at
}

pub struct PlanPolicies {
    pub max_depth: u8,                         // v1 默认 1 层 Sub-PM
    pub max_nodes: u32,                        // 默认 64
    pub fanout_cap: u32,                       // 默认 6
    pub max_running: u32,                      // 默认 3；v1 实际串行
    pub max_revisions: u32,                    // 默认 8
    pub stall_threshold: u32,                  // 默认 3
    pub reserve_ratio: f32,                    // 默认 0.20
}

pub struct TaskSpec {
    pub task_id: TaskId,
    pub kind: NodeKind,
    pub title: BoundedText,
    pub accountable: OwnerRef,                 // 交付责任人；不决定谁执行
    pub contract: TaskContract,
    pub inputs: Vec<InputRef>,                 // (task, slot) / evidence / external
    pub outputs: Vec<OutputSlot>,              // name + schema + merge policy
    pub read_set: Vec<ScopePattern>,           // 声明的读取范围
    pub write_set: Vec<ScopePattern>,          // 声明的写入范围
    pub acceptance: Vec<CriterionRef>,         // 冻结验收；最终解析到 acceptance-gate
    pub budget: TaskBudget,
    pub priority: Priority,
    pub expansion: ExpansionState,
    pub inherited_decisions: Vec<DecisionRef>, // 跨分支必须继承的显式决策
    pub forbidden: Vec<BoundedText>,           // 明确禁止的做法/路径
    pub obligations: Vec<Obligation>,          // 未决问题/待补证据（初始可为空）
}

pub enum NodeKind {
    Deliverable,                               // 可独立验收的交付物
    Checkpoint,                                // 中间可检查点，不单独对外交付
    Verify { of: TaskId },                     // 独立验证节点
    Merge { inputs: Vec<(TaskId, String)> },   // 组合产物 + 组合验收
    SubPlan { child: PlanId },                 // 一级 Sub-PM
    Gate { reason: GateReason },               // 人工审批/外部前置条件
}

pub struct TaskContract {
    pub objective: BoundedText,
    pub non_goals: Vec<BoundedText>,
    pub interfaces: Vec<FrozenInterface>,      // 此任务承诺/依赖的接口
    pub allowed_tools: Vec<String>,
    pub permission_ceiling: PermissionCeiling,
    pub report_schema: String,                 // 回执 schema id
    pub exit_contract: Option<ExitContract>,   // SubPlan/Merge 必填
}

pub struct FrozenInterface {
    pub interface_id: InterfaceId,
    pub path: String,                          // 文件/模块/符号
    pub version_hash: String,                  // 冻结内容的哈希
    pub owner: Option<TaskId>,
}

pub enum PlanEdge {
    Data { from: SlotRef, to: TaskId, slot: String },
    Contract { from: TaskId, interface_id: InterfaceId, hash: String, to: TaskId },
    Order { before: TaskId, after: TaskId, reason: OrderReason },
    WriteConflict { a: TaskId, b: TaskId, scope: ScopePattern },
}

pub struct TaskBudget {
    pub tokens: Option<u64>,
    pub wall_ms: Option<u64>,
    pub max_calls: Option<u64>,
    pub max_attempts: u32,
}

pub enum ExpansionState {
    Coarse,
    Expanded { child_plan: PlanId, expanded_at_ms: u64 },
}

// ---------- 运行时状态（存 header；不可变修订之外） ----------
pub struct TaskRuntime {
    pub task_id: TaskId,
    pub instances: Vec<TaskInstanceRuntime>,   // 定义变化产生新实例；旧实例只读
}

pub struct TaskInstanceRuntime {
    pub definition_hash: String,               // canonical(TaskSpec) 的哈希
    pub first_revision: RevisionId,
    pub status: PlanTaskState,
    pub assigned: Option<Assignment>,          // 执行者；由 scheduler/07 写入
    pub attempts: Vec<AttemptRecord>,          // 有界
    pub acceptance: Option<AcceptanceBinding>,
    pub last_updated_ms: u64,
    pub stale_reason: Option<StaleReason>,
    pub superseded_by: Option<SupersededBy>,
}

pub enum PlanTaskState {
    Planned, Ready, Running, WaitingInput, Submitted,
    Accepted, Rejected, Failed, Cancelled, Stale, Superseded,
}

pub struct AttemptRecord {
    pub attempt_epoch: AttemptEpoch,
    pub contract_id: String,                   // 与 07 的 ContractId 对齐
    pub run_id: Option<RunId>,                 // 计划只引用，不拥有
    pub receipt_id: Option<String>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub status: AttemptStatus,                 // Running | Completed | Partial | Failed | Cancelled | Interrupted
    pub receipt: Option<AttemptReceipt>,       // 有界摘要，不含 transcript
    pub output_fingerprints: BTreeMap<String, String>, // slot -> 输出内容哈希
    pub failure_fingerprint: Option<String>,
    pub observed_reads: Vec<ScopePattern>,
    pub observed_writes: Vec<ScopePattern>,
}

pub struct AttemptReceipt {
    pub receipt_id: String,
    pub attempt_epoch: AttemptEpoch,
    pub status: ReceiptStatus,                 // 与 07 对齐
    pub base: SourceFingerprint,
    pub deliverables: Vec<DeliverableReport>,  // 产物 id/版本/验收自述
    pub verified_claims: Vec<VerifiedClaim>,   // 结论 + evidence refs
    pub unknowns: Vec<Unknown>,
    pub needs_input: Vec<NeedInput>,
    pub usage: BudgetUsage,
}

pub struct EvidenceRef {
    pub evidence_id: EvidenceId,
    pub artifact_id: ArtifactId,
    pub artifact_version: String,              // 内容哈希优先
    pub locator: String,                       // file:line / test id / log offset
    pub scope: Vec<String>,
    pub source: SourceFingerprint,
    pub observed_at_ms: u64,
    pub status: EvidenceStatus,                // Current | Historical | Unknown
}

pub struct SourceFingerprint {
    pub head: String,
    pub tracked_dirty_digest: String,
    pub untracked_digest: String,
    pub config_digest: String,
    pub env_digest: String,
    pub model_id: String,
    pub toolchain: String,
}

pub struct AcceptanceBinding {
    pub task_instance: TaskInstanceId,         // (plan_id, task_id, definition_hash)
    pub revision: RevisionId,
    pub attempt_epoch: AttemptEpoch,
    pub artifact_versions: Vec<(ArtifactId, String)>,
    pub criteria_hash: String,
    pub verifier: String,                      // acceptance-gate 的稳定身份
    pub report_id: String,
    pub checked_at_ms: u64,
    pub decision: AcceptanceDecision,          // Accepted | Rejected | Unverified
}

// ---------- 变化与影响 ----------
pub enum Change {
    EvidenceVersion { evidence_id: EvidenceId, new_version: String },
    ArtifactVersion { artifact_id: ArtifactId, new_version: String },
    InterfaceHash { interface_id: InterfaceId, new_hash: String },
    TaskDefinition { task_id: TaskId },
    Environment { before: SourceFingerprint, after: SourceFingerprint },
    GoalOrAcceptance { reason: String },
    PlanRevision { from: RevisionId, to: RevisionId },
}

pub struct ImpactReport {
    pub graph_rev: RevisionId,
    pub must_reverify: Vec<TaskId>,
    pub reusable: Vec<TaskId>,                 // 指纹未变，可复用已有产物
    pub unknown: Vec<TaskId>,                  // 未声明/不可判定，必须重验
    pub stale_acceptances: Vec<TaskInstanceId>,
    pub blocked_frontier: Vec<(TaskId, BlockReason)>,
    pub reasons: Vec<ImpactReason>,
}

// ---------- 进度与触发 ----------
pub struct ProgressView {
    pub graph_rev: RevisionId,
    pub counts: BTreeMap<PlanTaskState, u32>,
    pub frontier: Vec<TaskId>,                 // 最多 K 项
    pub running: Vec<TaskId>,
    pub blocked: Vec<(TaskId, String)>,
    pub last_accepted: Option<(TaskId, ArtifactId, String)>,
    pub latest_failure: Option<(TaskId, String)>,
    pub open_unknowns: Vec<Unknown>,
    pub budget: BudgetView,
    pub stall_count: u32,
    pub triggers: Vec<ReplanTrigger>,
}

pub enum ReplanTrigger {
    NoNewEvidence { stall_count: u32, since_ms: u64 },
    RepeatedFailure { task: TaskId, fingerprint: String },
    InterfaceConflict { interface_id: InterfaceId, detail: String },
    BudgetExhausted { remaining: u64, critical_path_estimate: u64 },
    UnknownDependency { task: TaskId, reason: String },
    GoalChanged { old_hash: String, new_hash: String },
    VerificationRejected { task: TaskId, report_id: String },
}

// ---------- 投影 ----------
pub struct PlanNodeView {
    pub task_id: TaskId,
    pub title: String,
    pub kind: String,                          // deliverable/checkpoint/verify/merge/subplan/gate
    pub status: PlanTaskState,
    pub blocked_reason: Option<String>,
    pub accountable: String,                   // PM / Sub-PM / 人
    pub assigned_worker: Option<String>,       // 运行时的实际执行者
    pub budget_used_ratio: f32,
    pub open_obligations: u32,
}

pub struct PlanView {
    pub graph_rev: RevisionId,
    pub graph_hash: String,
    pub approved: bool,
    pub nodes: Vec<PlanNodeView>,
    pub frontier: Vec<TaskId>,
    pub blocked: Vec<(TaskId, String)>,
}

pub struct SubPlanProjection {
    pub child_plan: PlanId,
    pub objective_hash: String,
    pub exit_contract_hash: String,
    pub state_counts: BTreeMap<PlanTaskState, u32>,
    pub frontier_len: u32,
    pub accepted_artifacts: Vec<(ArtifactId, String)>,
    pub unknowns: Vec<Unknown>,
    pub budget_used_ratio: f32,
    pub blockers: Vec<String>,
    pub last_receipt_digest: Option<String>,
}

// ---------- 纯算法（新 crate `kiana-plan`） ----------
pub fn canonical_graph_hash(revision: &PlanRevision) -> String;
pub fn validate(revision: &PlanRevision) -> Result<(), Vec<PlanDiagnostic>>;
pub fn ready_set(plan: &PlanRevision, runtime: &TaskRuntimeMap, env: &SourceFingerprint)
    -> Vec<TaskId>;
pub fn blocked_reasons(plan: &PlanRevision, runtime: &TaskRuntimeMap) -> Vec<(TaskId, BlockReason)>;
pub fn impact_set(plan: &PlanRevision, runtime: &TaskRuntimeMap, changes: &[Change])
    -> ImpactReport;
pub fn progress_view(plan: &PlanRevision, runtime: &TaskRuntimeMap, budget: BudgetView)
    -> ProgressView;
pub fn evaluate_stall(history: &[ProgressSignal], policy: &PlanPolicies)
    -> Option<ReplanTrigger>;
pub fn project_subplan(plan: &PlanRevision, runtime: &TaskRuntimeMap, detail: ProjectionDetail)
    -> SubPlanProjection;
```

### 影响集算法（确定性伪代码）

```text
impact_set(changes):
  seeds = direct_consumers(changes) ∪ redefine_seeds(changes)
  affected = reverse_closure(seeds, edges = Data ∪ Contract)   # Order/WriteConflict 不传
  # 两阶段：先保守标红，再按指纹复活
  red = topo_sort(affected)
  for task in red:
      new_input_fp = fingerprint(task, input_evidence_versions, env, interface_hashes)
      old = runtime.accepted_fingerprint(task)
      if new_input_fp == old.input_fp and output_fp(old) == output_fp(runtime):
          mark_reusable(task); stop_propagation(task)          # change pruning
      else:
          mark_reverify(task)
  for task with unknown_read_set or missing_version:
      mark_unknown(task)                                       # fail-closed
```

### 存储布局（Work 文档 v3 片段）

```json
{
  "version": 3,
  "works": {
    "1": {
      "workUid": "...",
      "objective": "...",
      "plans": {
        "root": {
          "planId": "root",
          "graphRev": "rev-3-...",
          "revisionNo": 3,
          "graphHash": "sha256...",
          "approved": { "graphHash": "sha256...", "envelopeHash": "sha256...", "atMs": 0 }
        }
      },
      "planRevisions": {
        "root": [
          { "schemaVersion": 1, "revisionNo": 1, "parent": null, "graphHash": "...",
            "nodes": {}, "edges": [], "narrative": null, "policies": {} }
        ]
      },
      "planTasks": {
        "root": {
          "taskId": "build-api",
          "instances": [
            { "definitionHash": "...", "status": "accepted", "attempts": [], "acceptance": {} }
          ]
        }
      }
    }
  }
}
```

> 计划字段的 `graph_hash` 与落盘字节必须同源：先按 `kiana-json` 规范化，再哈希；不得对 `serde_json::Value` 的默认键序直接哈希。`work_store.rs:169/545` 现有 `serde_json::to_value` 路径需在落地前核对 durable 写入层是否已统一到 `kiana-json`；`kiana_durable::JsonValue` 是 `kiana_ai::JsonValue` 再导出（`crates/kiana-durable/src/types.rs:64`），最终是 `serde_json::Value`（`crates/kiana-ai/src/types.rs:86`），不能假定它保持 JS 键序。

### 计划服务接口（供 PM / scheduler / gate 使用）

```rust
#[async_trait]
pub trait PlanService {
    /// PM 读取当前前沿与短视图；不返回 transcript。
    async fn plan_view(&self, work_uid: &str, token_budget: usize) -> Result<PlanView, PlanError>;

    /// PM 提交 delta；expected_graph_rev CAS；返回新 graph_rev 或 typed error。
    async fn apply_plan_delta(&self, work_uid: &str, expected_graph_rev: &str, delta: PlanDelta)
        -> Result<PlanApply, PlanError>;

    /// scheduler/acceptance-gate/fact-store 查询影响集。
    async fn impact(&self, work_uid: &str, changes: &[Change]) -> Result<ImpactReport, PlanError>;

    /// 记录一次尝试的开始/结束（由 worker-delegation / scheduler 调用）。
    async fn record_attempt(&self, work_uid: &str, task: &TaskId, attempt: AttemptRecord)
        -> Result<(), PlanError>;

    /// 由 acceptance-gate 写入；其他调用者返回 PlanError::ForbiddenWriter。
    async fn apply_acceptance(&self, work_uid: &str, binding: AcceptanceBinding)
        -> Result<(), PlanError>;

    /// 供 context-builder 使用的确定性进度视图。
    async fn progress(&self, work_uid: &str) -> Result<ProgressView, PlanError>;

    /// 父级看子计划；detail 控制下钻。
    async fn project_subplan(&self, parent_work_uid: &str, child_plan: &PlanId,
                             detail: ProjectionDetail) -> Result<SubPlanProjection, PlanError>;
}
```

## 与其他模块的接口

| 模块 | 本模块提供 | 对方提供/约束 | 明确禁止 |
|---|---|---|---|
| `pm-orchestrator` | `plan_view`、`frontier`、`apply_plan_delta(work_uid, graph_rev, delta)`、`impact`、`progress`、`ReplanTrigger` | 语义决策、`TeamDecision`、`DispatchSpec`、replan 策略、审批请求 | PM 直接改节点状态/验收/`graph_rev`；绕过 CAS；读 transcript |
| `worker-delegation` | `TaskId`（与 `DeliverableId` 同串）、任务契约、`frontier`、写冲突/接口冻结信息 | `DelegationEnvelope`、`WorkReceipt`、`attempt_epoch`、`ContractChangeRequest`、`PlanRights` | 自行新增/删除计划节点；改验收标准；把回执直接标 `Accepted` |
| `worker-runtime` | 任务只读视图、尝试记录 | 执行结果、工具回执、`observed_reads/observed_writes`、取消信号 | 读计划正文并自行改道；把 transcript 写入计划 |
| `work-scheduler` | `frontier`、并行候选、写冲突、预算与关键路径 | `admit`/队列/配额、`begin_child_run`/`finish_child_run`、取消树 | 绕过 `admit`；创建未声明任务；静默并行写冲突分支 |
| `acceptance-gate` | 冻结验收、任务实例、产物版本、组合版本要求 | `AcceptanceDecision`、`AcceptanceReport`、verifier 身份、受检 artifact versions | 其他写入者写 `Accepted`；无版本的语义通过；force accept 绕过证据 |
| `work-ledger` / recovery | 计划 schema、修订/运行时序列化、迁移测试 | 持久化事务、header 权威、备份/回滚、`activeRunId` | 新建第二套计划数据库；绕过 `check_record_version`；恢复时重放副作用 |
| Context Builder / fact store | `PlanView`/`ProgressView`/`SubPlanProjection`、`ImpactReport` | 事实版本、`SourceFingerprint`、证据 locator、token 预算 | 把候选记忆写成事实；把进度摘要当验收；隐藏最新失败 |
| memory / RAG | 无（只读候选） | 候选、来源、适用范围 | 直接改计划/事实状态；把“检索到”当“当前为真” |
| 前台 assistant / TUI / RPC | `PlanView`、`PlanDocument` 渲染、diff、审批绑定 | 用户批准/拒绝/改目标；展示进度与缺口 | 用旧批准执行信封外变更；把 Markdown 当执行权威 |
| `kiana-evals` | 计划修订、尝试、影响集、trigger、进度的导出 | 三臂同模型/同快照/同验收的任务级结果 | 只报平均分；隐藏失败任务；把计划 token 算进 Worker 预算而不单列 |

**事件**：`PlanRevisionAppended`、`TaskAttemptStarted/Finished`、`TaskSubmitted`、`TaskAccepted/Rejected`、`TaskInvalidated`、`TaskSuperseded`、`ReplanSuggested`、`PlanApproved`、`SubPlanProjected`。事件走 Work 事件协议版本门控；写入前经 `kiana-json`；旧消费者忽略未知 type（沿用 `WORK-DOMAIN-MODEL.md` §9 的兼容策略 [R37]）。

**恢复语义**：`PlanService` 从 header 的 `plans`/`planTasks` 重建视图；`planRevisions` 只读；恢复时若 tip 指向不存在的修订或 `graph_hash` 不匹配 → fail-closed，标 `NeedsReconciliation`，不自动重放。迟到 Attempt 只以 `Historical` 记录，不能覆盖当前 `Accepted`。

## Kiana 现状差距与落地切入点

### 已有资产（可直接复用/必须对齐）

| 现有能力 | 位置 | 与本模块的关系 |
|---|---|---|
| Work 账本文档 v2（`version: 2`、`nextWorkId`、`works`、nested `runs`；`WORK_RECORD_VERSION=1` 是记录版本，不是文档版本） | `crates/kiana-session/src/subagent/work_store.rs:40-51`、`:980-1025` | 计划字段加在同一文档 v3；header 仍是唯一权威 |
| `WorkHeader` 无计划字段；`active_run_id` 最多一个非终态 Run | `work_store.rs:980-1025`、`:1009`；`WORK-DOMAIN-MODEL.md:94,212` | 计划模块不假设 Run 并发；v1 Attempt 串行 |
| `WorkPlanId` 只是 opaque string，`WorkRequest.plan_id` 只是关联 | `crates/kiana-session/src/subagent/work.rs:66-71`、`:146-155` | 复用 `WorkPlanId` 字符串为 `PlanId`，但计划内容另建；不改变 wire 兼容 |
| `WorkRequest` 只有 Run 级 `token_budget/timeout_seconds/max_calls` | `work.rs:184-190` | 计划 `TaskBudget` 需要跨任务分配；Run 级字段保留，作为执行上限 |
| `WorkEvidence` 有 tool/args/output sha256 与有界原始 JSON | `work.rs:379-399` | `EvidenceRef` 复用哈希与 locator，不重复存原始输出 |
| `WorkResult` 含 terminal/usage/acceptance/evidence/session_file/isolation/review_gate | `work.rs:458-492` | `AttemptReceipt` 只取有界摘要；完整结果留在 Run |
| `WorkGraph` 是只读投影，边只有 `resumedFrom`，`runnable()` 不启动任何东西 | `crates/kiana-session/src/subagent/work_graph.rs:1-14,55-67,220` | 不复用为 PlanGraph；新增独立 `PlanGraph` 投影，WorkGraph 保持 Run 血缘 |
| durable 任务图视图（`TaskGraphView`/`TaskGraphBlocking`）与 `TaskRecord` 的状态/`JoinPolicy`；identity 是 `ConversationId/TaskId`；`restart_limit` 在 `HarnessSettings` | `crates/kiana-durable/src/harness/task_graph.rs`；`crates/kiana-durable/src/types.rs:1988-2076` | 不复用为计划图；可借用 Waiting/JoinPolicy 术语；计划图的 id/budget/边语义不同 |
| `plan-mode` custom entry：最后一个 entry 生效；只是展示状态 | `crates/kiana-session/src/agent_session/plan_artifacts.rs:120-126,261-274` | 作为 `PlanDocument` 的渲染/审批视图，不作为权威 |
| `<work-context source="user_data">` 有界、XML 转义；不注入 transcript | `crates/kiana-session/src/work_context.rs:810-926` | 新增有界 `<work-plan>` / 扩展 `<work-context>`，仍走同一请求编译路径 |
| `AcceptanceReport`/`AcceptanceLeaf` 已有 criteria family、checked/holds/detail | `crates/kiana-session/src/acceptance.rs:61-145` | 需要新增 artifact version/scope 绑定；语义验收走 review gate |
| Work 迁移 v1→v2 有备份、fail-closed、回滚 | `WORK-DOMAIN-MODEL.md` §8 | v2→v3 沿用同一纪律 |

### 差距（按优先级）

1. **没有计划对象**：`WorkHeader` 无 `plans/planRevisions/planTasks`；`WorkPlanId` 只是占位。需要新增 v3 schema 与迁移。
2. **没有任务状态机**：现有 Work 生命周期是 Run 级；`PlanTaskState`、`Stale`、`Superseded`、`blocked` 派生、`Accepted` 写入权限都没有。
3. **没有影响集**：现有 `WorkGraph` 只有 `resumedFrom`；没有数据/契约/顺序/写冲突边，也没有指纹早停。
4. **没有证据版本绑定**：`AcceptanceReport` 有 `workdir` 和 criteria，但没有 `artifact_version`、`revision`、`attempt_epoch`；验收无法区分“同一路径的新旧内容”。
5. **没有计划投影/进度**：`work_context.rs` 只注入 objective/constraints/acceptance；PM 看不到前沿、阻塞、失败与未知（05 的 `SituationPacket` 需要 S1）。
6. **没有修订协议**：`plan-mode` 的最后 entry 生效，没有校验、没有 CAS、没有审批哈希、没有修订预算。
7. **没有 Sub-PM 计划汇总**：只能靠 transcript/最终报告，无法做出口契约与未决义务核对。
8. **并行结构缺口**：`activeRunId` 唯一、跨 Work 并行未实现；计划模块先支持串行 Attempt，并行是 scheduler/ledger 的独立门槛。
9. **JSON 写入路径**：`work_store.rs:169/545` 使用 `serde_json::to_value`，且 `kiana_durable::JsonValue` 是 `kiana_ai` 的 `serde_json::Value` 别名；计划哈希要求规范化字节，落地前必须在 durable 写入层核对/统一到 `kiana-json`。

### 落地切入点（新 crate + 现有模块）

- **新 crate `kiana-plan`**：纯数据与算法，无 I/O、无 tokio、无 `kiana-session` 依赖；依赖 `kiana-json`、`serde`、`thiserror`。放 `PlanRevision`/`TaskSpec`/`PlanEdge`/`validate`/`ready_set`/`impact_set`/`progress_view`/`project_subplan`/`canonical_graph_hash`。新增 workspace member 并同步 `ARCHITECTURE.md` 附录 A。
- **`kiana-session`**：新增 `subagent/plan_store.rs`（实现 `PlanService` 的持久化与 CAS，读写 `kiana.work_records` v3）和 `subagent/plan_view.rs`（投影/事件）；`agent_session` 侧只做适配，不复制算法。`work_store.rs` 负责 v2→v3 迁移与 `check_record_version`。
- **`kiana-session` 的 `plan-mode`**：`plan_artifacts.rs` 继续只负责展示状态；新增“从 `PlanRevision` 渲染 Markdown、把审批绑定到 `graph_hash`”的适配，不允许 Markdown 反向覆盖图。
- **`kiana-session` 的 `work_context.rs`**：新增 `PlanProjection` 有界附件；复用 `bound()` 与 XML 转义；`source="user_data"`；必须包含最新失败、未知、预算与待决问题；token 上限可配置。
- **`acceptance`/验收 gate**：扩展 `AcceptanceReport` 的落盘信封（新增 `artifactVersions`、`revision`、`attemptEpoch`、`criteriaHash`），由 `acceptance-gate` 写入；计划模块只接受该 gate 的绑定。
- **`worker-delegation`**：`TaskId` 与 `DeliverableId` 同串；`DelegationEnvelope` 从 `TaskSpec` 生成；`WorkReceipt` 映射为 `AttemptReceipt`；`PlanRights` 控制 Sub-PM 是否能提交子计划。
- **`work-scheduler`**：读取 `frontier`/并行候选/写冲突；`begin_child_run`/`finish_child_run` 回调计划记录 attempt；`admit` 是唯一准入。

### 实施切片（按用户“先闭环后并行”）

| 切片 | 内容 | 完成门槛（可证伪） |
|---|---|---|
| P0 | `kiana-plan` 类型 + validator + canonical hash + golden | 循环/重复/跨计划/缺验收被拒；字节稳定 |
| P1 | Work 文档 v3 + 迁移 + `PlanService` 持久化/CAS | v2 fixture 迁移字节稳定、回滚可用；旧二进制拒绝 v3 |
| P2 | PM+单 Worker 闭环：`PlanDelta`→任务→Attempt→回执→`Submitted`→gate→`Accepted` | A→B→A、迟到回执、重启恢复、旧证据不能验收新版本 |
| P3 | 影响集 + 证据版本绑定 + 前端展示 | 未提交文件/配置/接口变化能触发正确重验；无关修改不重查 |
| P4 | 进度视图 + 无进展 trigger + 预算/关键路径 | 回放数据上 trigger precision/recall 达标；不重复触发 |
| P5 | 并行准入 + Merge 组合验收 | 写冲突被拒/串行；组合版本验收通过；实际并发与收益有记录 |
| P6 | 一级 Sub-PM + 汇总投影 + 出口契约 | 父级不读 transcript 也能复核；子计划失败能被父级发现 |

## 验证与评测

### 确定性测试（不依赖网络、模型、墙钟）

| 测试 | 场景 | 期望 |
|---|---|---|
| `validator_rejects_cycle_duplicate_cross_plan` | 环、重复 id、自依赖、跨计划边、缺验收、输出槽位不存在 | 返回 typed `PlanDiagnostic`，不落盘；错误可定位到节点/边 |
| `graph_hash_byte_stable` | 同一图不同插入顺序/键序/数字格式 | `kiana-json` 规范字节与 `graph_hash` 完全一致；golden 固定 |
| `revision_append_only_and_pinned` | 追加 rev2，旧 Attempt 指向 rev1 | rev1 可读、不可改；Attempt 的 `revision` 仍为 rev1；删除/覆盖被拒 |
| `impact_data_contract_only` | Data/Contract/Order/WriteConflict 各一条变化 | 只有 Data/Contract 下游进 `must_reverify`；Order 下游保持可复用 |
| `impact_fingerprint_pruning` | 上游重算但输出指纹相同 | 下游 `reusable`，不重复验证；报告有停止原因 |
| `impact_unknown_fail_closed` | 无 `read_set`/无版本/未声明读取 | 任务进 `unknown`，`Accepted` 变 `Stale`，不可静默复用 |
| `acceptance_version_binding` | 同一路径内容变化、旧证据仍在 | 新版本不能沿用旧 `AcceptanceBinding`；旧绑定保留为历史 |
| `accepted_only_from_gate` | PM/Worker 直接调状态写接口 | `ForbiddenWriter`；状态不变；审计有拒绝事件 |
| `terminal_immutable_late_receipt` | 终态后迟到回执/重复回执 | 只追加历史；幂等键去重；当前状态不被覆盖 |
| `blocked_is_derived` | 阻塞原因消失/出现 | 不持久化 blocked；`frontier` 与原因即时变化 |
| `parallel_admission_write_conflict` | 两任务写集相交/接口未冻结 | 拒绝并行或要求 Order 边；scheduler 收到 typed reject |
| `merge_requires_combined_acceptance` | 两个分支各自通过，但组合版本未验 | Merge 保持 `Submitted`；组合验收通过后才 `Accepted` |
| `stall_hysteresis_once` | 连续无进展、部分进展、再停滞 | 阈值触发一次；进展使计数下降；同一停滞段不重复 trigger |
| `revision_budget_force_accept` | 超过 `max_revisions`，最新计划非法 | 不绕过 validator；返回 `Degraded`/升级，不自动执行 |
| `subpm_projection_no_transcript` | 父级请求 Summary/Drilldown | Summary 无节点正文；Drilldown 只含 locator；超限被截断并可审计 |
| `migration_v2_v3_and_rollback` | 真实 v2 fixture（含旧 Run、特殊 id） | 迁移后字节稳定；备份/回滚；旧二进制拒绝；计划字段为空但可创建 |
| `plan_mode_never_authority` | 重新加载会话、plan-mode entry 与图不一致 | 图/`graph_hash` 为准；Markdown 只展示；不一致显式报警 |
| `critical_path_budget_degrade` | 预算低于关键路径剩余 | 发 `BudgetExhausted`；非关键节点暂停；不超预算 |
| `work_graph_unchanged` | 新增计划投影后重建 WorkGraph | WorkGraph 仍只有 Work/Run 与 `resumedFrom`；不混入计划边 |

### 评测设计（同模型、同快照、同验收）

- **三臂**：A 单 Agent；B PM + 单 Worker；C PM + 按需并行（含可选一级 Sub-PM）。同一 DeepSeek 模型、同一仓库快照、同一冻结验收、同一工具权限与预算上限；任务级 paired 设计。
- **主指标**：
  - 独立验收率：由 `acceptance-gate` 在受检 artifact version 上判定，非 Worker 自报；
  - 误判完成率：声称完成但独立验收失败/存在未覆盖验收项的比例；
  - 全链路 token（PM + Worker + 计划/验证开销分列）；
  - wall-clock；
  - 任务成功率与“带缺口停止”的显式率。
- **次指标**：
  - 影响集 precision/recall：在 30–50 个种子变更（源码、测试、配置、环境、模型版本、接口）上，用实际重跑结果作 ground truth；recall 对已声明依赖必须 100%，precision 衡量过度重算；`unknown` 率单列；
  - 计划质量：validator 通过率、修订次数、`graph_hash` 审批后的变更率、被 gate 拒绝的计划率；
  - 空转检测：在录制轨迹上标注停滞段，测 precision/recall/首次触发延迟；阈值 2 vs 3 对比；
  - 并行：实际并发 Attempt 数、关键路径缩短、`serial_estimate / observed_wall`、合并失败率、token 倍率；
  - 进度视图：PM 决策所需字段缺失率、视图 token、与真实状态的一致性（golden）。
- **样本与统计**：先导 30–50 对任务，任务级 bootstrap 置信区间；不以单一平均分结论。任务来源覆盖 bug fix、功能增量、重构、测试补全、跨文件接口变更；避免只选“适合多 Agent”的任务。
- **证伪条件（必须写进评测报告）**：
  1. 若 B/C 在独立验收率或误判完成率上不优于 A（置信区间跨 0），则“持久计划 + PM 分工”的价值未证明；
  2. 若影响集对已声明依赖的 recall < 100%，或 `unknown` 率在常见编辑上过高导致必须全量重验，则自动复用不成立，退回保守重验；
  3. 若 C 的 token 超过 B 的 2x 且验收无显著提升，则默认并行关闭；
  4. 若空转 trigger 的 precision < 0.7 或造成明显 thrash，则不自动建议 replan；
  5. 若计划开销（计划 token + 校验/合并）超过总 token 的 15% 且无验收收益，则简化计划粒度。
- **确定性优先**：所有“能否复用/是否过期/写冲突/状态转移”用单元测试锁死；LLM 只用于语义验收的 review gate，并记录 judge 身份、prompt 哈希与抽样人工复核，避免把 judge 偏差当模块正确性 [R36]。

## 未解决风险

| 风险 | 说明 | 缓解 | 早期预警 |
|---|---|---|---|
| R1 隐式依赖导致漏失效 | 模型不声明读取，影响集低估；Build Systems à la Carte 明确依赖完整性的前提 | `read_set` + `observed_reads` + 未知 fail-closed + 周期性全量重验 | 线上出现“未改文件但证据过期”；impact benchmark unknown 率高 |
| R2 计划质量低 | 结构合法的 DAG 仍可能不可执行；PlanBench 约 12% 是直接反例 | validator + 外部验收 + 失败驱动展开 + 人工升级 | 计划被 gate 拒绝率高；修订次数逼近预算 |
| R3 单 Run 约束 vs 并行需求 | Kiana 目前 `activeRunId` 唯一，跨 Work 并行未实现 | v1 串行 Attempt；并行作为 scheduler/ledger 的独立迁移，计划模型不偷跑 | C 臂无法真正并发；实际并发度≈1 |
| R4 计划文档膨胀与迁移 | 完整快照重复存储；v3 破坏旧二进制 | 修订预算/保留策略；备份 + fail-closed + 回滚；超阈值再评估 sidecar | 单 Work 文档增长过快；迁移 fixture 失败 |
| R5 无进展阈值未校准 | 3 是 Magentic 实现默认，不是 Kiana 数据结论 | 录制轨迹校准；阈值可配置；trigger 只建议不执行 | trigger 频繁但 PM 都拒绝 |
| R6 写冲突动态出现 | 静态 `write_set` 不完整；实际写入可能越界 | 运行时 `observed_writes`；越界即串行/升级；隔离工作区 | 合并阶段出现未声明冲突/覆盖 |
| R7 Sub-PM 信息隐瞒 | 子 PM 只报好消息或漏报未决义务 | 出口契约 + obligations + 随机下钻 + 子级 no-progress | 父级验收时发现子级未知项 |
| R8 token/协调成本 | 多 Agent 约 15x token；编码任务收益不稳 | 默认单 Worker；并行门槛；预算降级；C 臂必须证明净收益 | token 超预算而验收无提升 |
| R9 证据 locator 腐烂 | 文件行号/测试 id 会随改动失效 | 每次验收重解析；artifact version + source fingerprint；失败即重验 | 旧 locator 大量无法解析 |
| R10 语义验收 judge 偏差 | LLM judge 的位置/冗长偏差；微调不能消除 | 确定性检查优先；独立 review gate；抽样人工复核；记录 judge | 同一产物不同顺序判定不一致 |
| R11 审批信封被绕过 | PM 用“微调”改变目标/验收/写域 | 信封哈希绑定；高风险动作强制重审；审计事件 | 批准后出现信封字段变化但无新审批 |
| R12 字节稳定与 schema 演进 | `serde_json` 路径、字段增删、旧数据 | kiana-json + golden + 版本化迁移 + 回滚 | graph_hash 与落盘字节不一致；恢复拒绝 |

**研究空白（必须诚实标注）**：公开工作没有给出“按事实/证据失效 + 验收版本绑定 + 计划修订预算”组合的完整实现与阈值；3 并发、3 次停滞、8 次修订、64 节点等默认值都是本模块工程裁定，不是论文结论。必须用 Kiana 自己的同模型三臂评测与确定性基准校准，不能引用不存在的研究支撑。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 规则：`exists=false` 或 `claim_status=wrong` 的引用未用于本文；修正项按修正后的内容使用；未核实项只列在附录，不支撑决策。本地 `reference_project` 引用已抽查；ClaudeCode 为社区非官方还原副本，行号只对该副本有效。

- [R1] Bazel. Skyframe. locator: `https://bazel.build/reference/skyframe`。状态：已核实（声明依赖、反向传递闭包、all-or-nothing invalidation + change pruning；支持 `env.getValue` 动态依赖）。
- [R2] Mokhov, Mitchell, Peyton Jones. Build Systems à la Carte. locator: `https://arxiv.org/abs/1809.04524`。状态：已核实（Shake 对 dirty 节点是挂起/暂停，不是重启；Excel/Bazel 才重启；缓存正确性依赖依赖声明完整性）。
- [R3] rustc dev guide. Incremental compilation. locator: `https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html`。状态：已核实（red/green 依赖图、try-mark-green、bail 不标绿）。
- [R4] Nx. Affected. locator: `https://nx.dev/ci/features/affected`。状态：修正（原文对受影响下游的列举（“such as...”）不是穷举；`dependsOn` 只排序，数据变化通过项目图/输入传播；引用时不得说成“所有下游都自动传播”）。
- [R5] Nextflow. Cache and resume. locator: `https://www.nextflow.io/docs/latest/cache-and-resume.html`。状态：已核实（task hash 包含 session id、process、container、env、CPU、输入 mtime+size、script、eval、globals、ext、bundled、stub 等；相同哈希复用）。
- [R6] W3C. PROV-O. locator: `https://www.w3.org/TR/prov-o/`。状态：已核实（Entity/Activity/Agent；`wasDerivedFrom`、`used`、`generatedAtTime`）。
- [R7] Temporal. Workflows. locator: `https://docs.temporal.io/workflows`。状态：已核实（event history、deterministic replay、workflow versioning）。
- [R8] DBOS. README 与 `dbos/_dbos.py`。locator: `reference_project/dbos-transact-py/README.md:143-151`、`reference_project/dbos-transact-py/dbos/_dbos.py:484,2906-2939`。状态：修正（exactly-once 语义的落点是 README 的 idempotency-key 示例，以及 `StepReservation`/`update_workflow_attributes` 的 step 注释；不是单独的并发执行页）。
- [R9] A2A. Life of a Task. locator: `reference_project/A2A/docs/topics/life-of-a-task.md`（亦见 `https://a2a-protocol.org/latest/topics/life-of-a-task/`）。状态：已核实（终态不可重启；细化用 `referenceTaskIds` 开新 Task；`contextId` 分组；产物按 `artifactId` 链跟踪版本，客户端负责版本链）。
- [R10] A2A. Specification. locator: `https://a2a-protocol.org/latest/specification/`；本地 `reference_project/A2A/specification/`。状态：已核实（Task/Context/Message/Artifact 关系）。
- [R11] Mastra. Workflows overview. locator: `https://mastra.ai/docs/workflows/overview`。状态：已核实（JSON workflow、snapshots、restart、代码变化后的 divergence guard）。
- [R12] deer-flow. batch dependencies 与配置。locator: `reference_project/deer-flow/backend/packages/harness/deerflow/subagents/batch_dependencies.py:1-23`、`reference_project/deer-flow/backend/packages/harness/deerflow/config/subagent_batches_config.py:1-35`。状态：已核实（`depends_on` 必须同批、无自依赖、`TopologicalSorter` 检环；`lease_seconds=120`、`max_items_per_batch=5_000`、`default_max_live_items=100`、`default_max_running_items=3`、`max_attempts=3`）。
- [R13] Claude Code（社区非官方还原副本）. `src/utils/tasks.ts`。locator: `reference_project/ClaudeCode/src/utils/tasks.ts:76-111,541-620`。状态：已核实（TaskSchema 的 `status/owner/blocks/blockedBy`、`.highwatermark`；`claimTask` 的 `task_not_found/already_claimed/already_resolved/blocked`；busy check 与原子领取）。注意：该副本不是官方源码，行号仅对该副本有效。
- [R14] Anthropic. Claude Code subagents 文档. locator: `https://code.claude.com/docs/en/sub-agents`。状态：已核实（subagent 只把最终报告返回主线程；主线程看不到中间步骤；brief 要自包含说明该做什么）。
- [R15] OpenAI Codex（本地源码）. plan mode 与 `update_plan`。locator: `reference_project/codex/codex-rs/core/src/session/approved_plan.rs:21-22,29-60`、`reference_project/codex/codex-rs/protocol/src/plan_tool.rs:17-25`。状态：已核实（审批对象是完整 Markdown 计划；批准后在新线程注入；fallback 上限 `MAX_FALLBACK_TOKENS=10_000`、`MAX_FALLBACK_ITEMS=32`；`update_plan` 注释明确是 todo/checklist，不是 plan mode）。
- [R16] Manus. Context Engineering for AI Agents: Lessons from Building Manus. locator: `https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus`。状态：已核实（todo.md 复述目标；持续重写 todo 而非每轮重写全部上下文；保留最新失败、不隐藏错误；文件系统作为外部记忆）。
- [R17] Anthropic. How we built our multi-agent research system. locator: `https://www.anthropic.com/engineering/multi-agent-research-system`。状态：已核实（约 15x token；90.2% 相对单 Agent Opus 4 提升；3–5 个并行 subagent；编码任务不适合；需要详细任务说明）。
- [R18] Cognition. Don't Build Multi-Agents. locator: `https://cognition.ai/blog/dont-build-multi-agents`。状态：已核实（默认单线程；多 Agent 丢失隐式决策、产生冲突约定/接口；需要共享完整 trace；并行需要可独立拆分的上下文）。
- [R19] Kim et al. LLMCompiler. locator: `https://arxiv.org/abs/2312.04511`。状态：已核实（planner 生成带 `$n` 依赖占位的任务 DAG；scheduler 调度就绪任务；replanner 处理失败）。
- [R20] Xu et al. ReWOO. locator: `https://arxiv.org/abs/2305.18323`。状态：已核实（planner 用变量占位计划；worker 填值；solver 汇总；减少重复观察）。
- [R21] Erdogan et al. Plan-and-Act. locator: `https://arxiv.org/abs/2503.09572`。状态：已核实（Planner/Executor 分离；Planner 在合成计划数据上训练，不能证明 prompt-only 规划能力）。
- [R22] Fourney et al. Magentic-One. locator: `https://arxiv.org/abs/2411.04468`；实现 locator: `reference_project/agent-framework/python/packages/orchestrations/agent_framework_orchestrations/_magentic.py:492,1154-1158`。状态：修正（论文在连续 2 轮无进展后、第 3 次停滞触发；代码默认 `max_stall_count=3` 且 `stall_count > max` 才触发；增量有 `-1` 滞回。引用时不得把“默认 3”说成论文阈值）。
- [R23] gpt-researcher（本地源码）. 计划修订上限与 force-accept。locator: `reference_project/gpt-researcher/multi_agents/agents/plan_review.py:1-23`、`reference_project/gpt-researcher/multi_agents/agents/orchestrator.py:108-121`。状态：已核实（`DEFAULT_MAX_PLAN_REVISIONS=3`；超过上限抛错，边路由按 force-accept 继续，避免递归上限崩溃）。
- [R24] open-swe（本地源码，LangChain）. worker launch 幂等。locator: `reference_project/open-swe/packages/runtime-api/src/runtime_api/workers.py:15-18,59-61`。状态：修正（项目归属是 LangChain，不是 OpenAI；`launch_worker` 以 `tool_call_id` 幂等，重复启动返回既有 worker；本模块未引用 settled 语义）。
- [R25] Cemri et al. Why Do Multi-Agent LLM Systems Fail?（MAST）. locator: `https://arxiv.org/abs/2503.13657`。状态：修正（失败分类包含 step repetition、reasoning-action mismatch、verification failure、information withholding，摘要级已核实；具体百分比与正文/附录归因未逐图核读，本文不引用）。
- [R26] Ma et al. AgentBoard. locator: `https://arxiv.org/abs/2401.13178`。状态：修正（progress rate 是独立指标；CodeLlama 的数字是 Tool-Operation 单任务结果，不能当聚合结论；本文只用“进度与最终成功分离”这一定性结论）。
- [R27] Scaling Agent Systems（Agent Scaling）. locator: `https://arxiv.org/abs/2512.08296`。状态：修正（SWE-bench Verified：集中式多 Agent 50.6% vs 单 Agent 52.2%；Terminal-Bench：27.8% vs 34.4%；R²=0.413 的口径是“任务基础能力”指标；87% 指留出配置，不是“87% 的任务”）。
- [R28] Prasad et al. ADaPT. locator: `https://arxiv.org/abs/2311.05772`。状态：修正（ADaPT 在执行失败时递归分解；没有“向上层重规划”的机制；不要把它说成层级 replanner）。
- [R29] Sun et al. AdaPlanner. locator: `https://arxiv.org/abs/2305.16311`。状态：已核实（计划 + 反思/反馈细化；闭环执行）。
- [R30] Valmeekam et al. PlanBench / On the Planning Abilities of LLMs. locator: `https://arxiv.org/abs/2206.10498`（PlanBench）、`https://arxiv.org/abs/2305.15771`（Critical Investigation）。状态：修正（两个 locator 不能混用；后者报告 GPT-4 在其 Blocksworld 设置约 12% 成功率；本文不把该数字归到 PlanBench）。
- [R31] Kambhampati et al. LLM-Modulo. locator: `https://arxiv.org/abs/2402.01817`。状态：已核实（LLM 生成计划候选，外部验证器/批评器负责正确性；generate-test 循环）。
- [R32] The Complexity Trap. locator: `https://arxiv.org/abs/2508.21433`。状态：修正（具体数字按原文；结论是 observation masking 与 LLM 摘要相当或更好且更省，不能读成“只给摘要、隐藏失败更好”）。
- [R33] Concord. locator: `https://arxiv.org/html/2610.05281v1`。状态：修正（受控实验支持工具观察在文件改变后需更新；明确不覆盖全部派生事实、摘要、计划与旧决策，因此不能当“任务失效”依据）。
- [R34] Xia et al. Agentless. locator: `https://arxiv.org/abs/2407.01489`。状态：已核实（简单 localize→fix→validate 在 SWE-bench Lite 上以更低成本优于多个复杂 agent；支持“默认简单、不要过度编排”的对照）。
- [R35] Huang et al. Large Language Models Cannot Self-Correct Reasoning Yet. locator: `https://arxiv.org/abs/2310.01798`。状态：已核实（无外部反馈的 intrinsic self-correction 可能降低表现；支持外部 validator，不支持模型自评）。
- [R36] Zheng et al. Judging LLM-as-a-Judge. locator: `https://arxiv.org/abs/2306.05685`。状态：已核实（位置偏差、冗长偏差；微调可缓解但不能完全消除；验收不能只靠 judge）。
- [R37] Kiana. `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`。locator: 同文件 §2（header 权威）、§3（`activeRunId`）、§8（v1→v2 迁移/回滚）、§9（WorkGraph/事件）、§11（跨 Work 并行未实现）。状态：已核实（本地文件）。
- [R38] Kiana. Work 账本实现. locator: `crates/kiana-session/src/subagent/work_store.rs:40-51`（文档 v2；`WORK_RECORD_VERSION=1` 是记录版本）、`:169,545`（`serde_json::to_value`）、`:980-1025`（`WorkHeader`）。状态：已核实（本地文件；JSON 路径为现状，不是推荐做法）。
- [R39] Kiana. WorkGraph. locator: `crates/kiana-session/src/subagent/work_graph.rs:1-14,55-67,220`。状态：已核实（只读投影、仅 `resumedFrom` 边、`runnable()` 不启动）。
- [R40] Kiana. plan-mode artifact. locator: `crates/kiana-session/src/agent_session/plan_artifacts.rs:120-126,261-274`。状态：已核实（只观察 `plan-mode`；最后一个 entry 生效；展示状态）。
- [R41] Kiana. Work context 注入. locator: `crates/kiana-session/src/work_context.rs:810-926`。状态：已核实（`source="user_data"`、有界、XML 转义）。
- [R42] Kiana. 验收报告. locator: `crates/kiana-session/src/acceptance.rs:61,96,112-130`。状态：已核实（criteria family、checked/holds/detail；无 artifact version 绑定）。
- [R43] Kiana. durable 任务图视图与记录. locator: `crates/kiana-durable/src/harness/task_graph.rs`、`crates/kiana-durable/src/types.rs:1988-2076`。状态：修正（`TaskState`/`JoinPolicy` 可借鉴；`restart_limit` 在 `HarnessSettings`，不在 `TaskRecord`；图 identity 是 `ConversationId/TaskId`，不复用为计划图；具体视图类型为 `TaskGraphView`/`TaskGraphBlocking`）。
- [R44] Kiana. Work 请求/证据/结果. locator: `crates/kiana-session/src/subagent/work.rs:66-71,146-200,316-336,379-399,458-492`。状态：已核实（`WorkPlanId` 占位；Run 级预算；证据哈希；结果信封）。
- [R45] Kiana. `Kiana_Work_设计想法总览.md`。locator: 同文件 §1（PM/动态组队/事实版本）、§3（回执格式/上下文/验收）、§4（接缝/历史建议）、§6（评测）。状态：已核实（本地文件；用户想法与历史建议已按原文分栏，不把历史建议冒充用户原话）。
- [R46] Kiana. `Kiana_Work_对话记录.md`。locator: 04:29–04:45“只用来进行指挥和思考 / 自己决定需要多少员工 / sub pm / 事实版本”等原话段。状态：已核实（本地文件；仅用于确认用户方向，不把其中历史助手建议当用户要求）。
- [R47] 本设计套件. `05-pm-orchestrator.md`、`07-worker-delegation.md`。locator: 05 的 `PlanDelta`/`PlanView`/`frontier`/`apply_plan_delta` 接口；07 的 `DeliverableId`/`WorkReceipt`/`attempt_epoch`/`PlanRights`。状态：已核实（同批设计文档，用于接口对齐）。

### 附录：未核实来源（仅记录，不作为决策依据）

- [U1] HEFT/CPM、Leases、Sagas 等经典 DAG 调度/事务模式：调研阶段未打开可核查原文（部分链接不可用），本文未用其阈值或结论。
- [U2] OpenAI dot / Grok 的“内部 plan 对象”：无公开文档可核查，本文只把它当经验目标，不据此做结构决策。
- [U3] MAST 正文/附录中的逐项百分比与 Magentic-One 的消融具体数字：仅核到摘要级结论，未逐图核读，本文不引用具体百分比。
- [U4] TRACE、Semantic Context Handoff、TVCACHE 等调研条目：未保留可打开且稳定的 locator，本文未用作决策依据；相关“保留失败/交接义务”的结论由 [R14][R16][R17] 支撑。
