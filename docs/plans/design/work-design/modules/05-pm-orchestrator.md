# 05 PM 控制循环与动态组队（PM Orchestrator）

> 模块 id：`pm-orchestrator`。本文把“项目经理”实现为 runtime 约束下的**决策器**，不是一个拥有全部工具、可以随时接管执行的更强 Agent。
>
> 三条铁律：PM 只决策不执行；PM 只提交验收、不产生 `Accepted`；PM 只看由 runtime 组装的、带版本的短情境包，不看全量历史与 Worker transcript。动态组队是收益/成本核算后的例外，不是默认姿势。

## 职责与边界

### 职责

1. **每轮情境评估**：读取 Work 契约、计划前沿、有效事实、回执摘要、预算、准入容量与截止时间，判断“现在缺什么、下一步做什么”。
2. **分解与依赖排序**：提出 `PlanDelta`，把一个目标拆成有依赖关系的节点；实际计划状态由 `plan-task-graph` 持久化。
3. **动态组队**：决定不派工、单 Worker、并行 Worker 还是一级 Sub-PM；写出可审计的 `TeamDecision`，而不是只留一句“任务复杂，建议拆”。
4. **派工与取消**：为每个任务填写自包含的 `DispatchSpec`；取消过期、冲突或不再值得的分支。
5. **回执复核**：判断回执是否覆盖验收标准、证据是否可定位、适用版本是否仍当前；不足时要求补证或重派，**不自己下钻执行**。
6. **生命周期决策**：提交验收、重规划、带缺口停止、升级给用户；所有决策走同一套封闭动作集。
7. **审计**：每轮写 `PmRoundRecord`（包哈希、动作、理由、引用事实、预算前后、策略版本、模型 id），使“为什么招人/为什么停”可回放。

### 不负责

| 事项 | 归属模块 | PM 的权限 |
|---|---|---|
| 任务图持久化、DAG 状态、节点重排 | `plan-task-graph` | 只能提交 `PlanDelta`，不能直接写节点状态 |
| 任务协议、任务生命周期、AgentCard/能力协商 | `worker-delegation` | 只能发 `DispatchSpec`；拒绝/超时由协议层返回 |
| 工具执行、文件修改、命令运行 | `worker-runtime` | 不持有 Bash/Edit/Write/Read/Grep，不直接跑命令 |
| 并发准入、队列、配额 | `work-scheduler` | 不能绕过；被拒时收到 typed reject |
| 验收判定、证据复核、写 `Accepted` | `acceptance-gate` | 只读 verdict；不能写验收状态 |
| 事实存储、证据索引、版本投影 | Context Builder / fact store | 只读 packet 与有界 `evidence.read` |
| Work header / Run 状态 | `WorkStore` | 不直接 set state；通过提交/取消 API |
| 用户沟通、最终解释 | 前台 assistant | 升级时给结构化理由与选项，不冒充用户 |

### 控制循环的一轮

```text
[1] runtime 构建 SituationPacket（确定性，无 LLM）
[2] policy.precheck（确定性优先级阶梯；可强制动作或拒绝）
[3] PM LLM 在封闭动作集内选择；最多 2 次有界 evidence.read
[4] runtime.validate（schema / 计划 / 预算 / 写域 / 深度 / 准入 / 事实新鲜度）
[5] runtime 执行动作（派工、取消、重验、提交验收）
[6] 回执批次到达：schema 校验 + 执行账本交叉核对 + 事实版本门控
[7] 进入下一轮；或到达终止/升级条件
```

一轮 = 一次 PM 决策。一个 batch = 一次派工集合及其回执（全部到达或超时）。**有未处理回执时禁止新派工**：PM 必须先消费回执，避免拿旧事实开新战线。并行分支可以先完成各自的 batch，但 PM 只在批次边界重估；提前失败的分支可以由 PM 用 `Cancel` 截断其余无关分支。

### 工具面与硬不变量

PM 的工具注册表只有：

- `evidence.read(evidence_id, range, reason)`：只读、有界（单次 ≤1K token，每轮 ≤2 次、≤4K token），返回带 locator 与 revision 的原文片段，不返回整份 transcript；必须记录读取理由。
- 编排动作 API（不是通用工具）：`dispatch`、`cancel`、`request_revalidation`、`submit_for_acceptance`、`replan`、`stop_with_gaps`、`escalate`。这些动作由 runtime 执行，PM 只提交结构化意图。

硬不变量：

- **PI-1**：PM 不能执行工具、写文件、改代码、运行测试。
- **PI-2**：PM 不能写 `Accepted`，也不能调用裸状态转换；验收只由 `acceptance-gate` 产生。
- **PI-3**：PM 的输入只能是 `SituationPacket`，不能直接读会话历史、Work 全量 JSONL 或 Worker transcript。
- **PI-4**：没有冻结验收标准、写域、预算、依赖与输出格式的派工一律拒绝；“基于你的发现去改”不是合法 brief。
- **PI-5**：进入 packet 的事实必须有来源、版本与依赖键；过期事实不得以 `Current` 出现。
- **PI-6**：Sub-PM 最多一层；Sub-PM 不能扩权、不能自批、不能继续 spawn。
- **PI-7**：所有决策必须是 typed JSON；自由文本只能出现在 `rationale`，不能产生副作用。
- **PI-8**：PM 不能修改验收标准、预算、权限、策略或自己的工具面；这些是 runtime/用户的所有权。用户暂停、取消、改目标永远高于 PM。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的（来源：`Kiana_Work_设计想法总览.md` 与 `Kiana_Work_对话记录.md`）

| 编号 | 想法 | 出处 | 本文如何采用 |
|---|---|---|---|
| U1 | 用户始终感觉在和同一个助手说话；内部围绕 Work 组织执行 | 总览 L7、L13-16 | 作为模块外部体验约束；PM 是内部角色，不直接面对用户 |
| U2 | Work Agent 只思考和指挥；信息由子 Agent 获取；减少 Bash 原始输出进入 PM 上下文 | 总览 L16、L38、L42 | 落为 PI-1/PI-3、短情境包与 `evidence.read` |
| U3 | PM 自己决定需要多少员工；特别复杂的项目可考虑一级 Sub-PM | 总览 L17；对话记录 2510–2575 | 落为 `TeamDecision` + 结构性准入；Sub-PM 默认关闭、最多一层 |
| U4 | Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项 | 总览 L42 | 落为 `Receipt` 的四个必有部分，并补 `stop_reason` 与逐条验收覆盖 |
| U5 | Context Builder 只给 PM 当前决策需要且仍然有效的信息 | 总览 L7、L18、L42 | 落为确定性的 `SituationPacket`，不是 LLM 摘要 |
| U6 | 事实复用要又准又快；借版本控制/依赖失效；Git 之外还要看未提交内容、新文件、配置、环境 | 总览 L18、L49 | 落为 `FactView` 的三态、`RevisionRef` 与依赖指纹 |
| U7 | 提交不等于接受；验收绑实际受检产物版本；旧 Run 迟到不覆盖当前 | 总览 L50 | 落为独立 Gate、`Unverified ≠ Passed`、三态事实 |
| U8 | Memory/RAG 只负责找候选 | 总览 L44 | 候选必须经 fact store 校验并带来源后才能进 packet |
| U9 | 首版单 PM 单 Worker，先验证 A→B→A、压缩后的两个请求、后台迟到与重启恢复，再并行/Sub-PM | 总览 L51 | 落为 P1 落地门槛；并行与 Sub-PM 后置且 opt-in |
| U10 | 三臂评测：单 Agent / PM+单 Worker / PM+按需并行；同 DeepSeek、同仓库快照、同验收；看独立验收率、误判完成率、总 token、耗时 | 总览 L63 | 落为 D12 与“验证与评测” |
| U11 | 何时值得加人/开 Sub-PM 尚未定；没有依据要求固定规模，也没有依据无限递归 | 总览 L57 | 落为收益/成本门槛与深度上限，而不是固定编制 |

### 调研新增的工程化部分（不是用户原话）

| 编号 | 新增内容 | 为什么需要 |
|---|---|---|
| R1 | 封闭动作集 + 确定性优先级阶梯（预算/轮次/停滞/循环/验收） | 让“停止、重规划、升级”可测试、可回放，不靠模型自评 |
| R2 | `TeamDecision` 的结构化字段与 runtime 硬门禁 | 把“任务复杂就拆”从口号变成可拒绝的预算/写域/依赖检查 |
| R3 | 回执 `status × stop_reason` 两维、逐条 criterion coverage、执行账本交叉核对 | 防止 `completed` 掩盖 `token_capped`，防止自报“完成”直接变通过 |
| R4 | Packet 固定布局、8–16K 起始预算、确定性裁剪、截断遥测、`evidence.read` 预算 | 防止 PM 上下文二次膨胀，也防止“摘要替代证据” |
| R5 | `BudgetLedger`：Work 总预算、任务切片、Verifier 预留、超支 fail-closed | 动态组队必须有价格，否则并行是免费幻觉 |
| R6 | 事实三态 + 依赖指纹 + early cutoff + 重入对账 | 版本失效只影响相关事实，避免整仓重查或旧结论复用 |
| R7 | PM/Verifier 盲化与 deterministic-first | 同模型互评有自偏好/谄媚/幻觉缺陷，不能做唯一门 |
| R8 | MAST 失败标签作为 runtime 检测器 | 把研究里的失败分类变成可观测指标，而不是事后复盘词 |
| R9 | Sub-PM 预算上限、剩余预算继承、结构性禁止再 spawn | 防止层级递归和预算穿透 |
| R10 | PM 决策测试集、动作指纹、挑战账本、重入事件 | 让 PM 的策略本身可回归测试，而不是只测最终代码 |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code Coordinator（`coordinatorMode.ts:111-335`） | PM 工具面只有 Agent/SendMessage/TaskStop 等；子任务以 `<task-notification>` 回传 task-id/status/summary/result/usage；要求 PM 综合而非转述；continue-vs-spawn 按上下文重叠判断；只读可并行，写重任务按文件集串行，验证可与实现并行 | 工具面收缩、typed notification、综合义务、按上下文重叠决定续用/新派、验证并行 | 规则主要写在 prompt 里，没有 runtime 硬门禁；默认鼓励并行；无 Work 级预算/事实版本；teammate 不能 resume |
| Claude Code Agent Teams（docs） | 共享任务列表、`blocked-by` 依赖、worker 自行 claim、lead 协调、不支持嵌套、单会话单团队 | `blocked-by` 依赖表达、任务完成钩子、lead 汇总 | worker 自 claim 与 peer messaging 会绕开“PM 是唯一决策者”；单团队/会话限制；功能仍受开关控制 |
| deer-flow Lead Agent（`lead_agent/prompt.py:607-648,1177-1193`） | “Subagents are optional. Default to direct execution.”；显式收益 vs 成本；每批重新评估；上下文隔离默认、快照可选；每响应/每 run 硬上限 | 默认不派工、收益/成本方程、每批重估、isolated/snapshot 选择 | 主要是 prompt 约束；不提供 Work 级事实版本与验收门；上下文快照是线程内快照，不等于跨 Work 的变更追踪 |
| deer-flow 子代理契约（`report_contract.py:35-92`、`status_contract.py:7-10,93,276-300`、`acceptance_checks.py:89,2075,2205-2268`） | 验收标准 ≤20 条、每条 ≤500 字符；行动声明必须带 `[rN tool]`；无引用 → UNVERIFIED；status 与 stop_reason 正交；capped 有输出仍 completed；验收检查确定性优先、`checked=False` 不静默通过 | 回执 schema、引用规则、两维状态、advisory 与 gate 分离、确定性叶子 | Python/LangGraph 实现；部分是 prompt + 后处理；自报仍可能错误；cap 数值需按 Kiana 复核 |
| deer-flow 容量与快照（`capacity.py:30-95`、`context_snapshot.py`） | max_running/max_queued、reject-or-queue、queue_timeout；`SubagentCapacityRejected`/`Timeout`；上下文快照与 turn budget | admission 的 typed 拒绝、队列超时、快照隔离 | 容量策略与其运行时绑定；快照不能替代事实版本；队列等待不能成为静默阻塞 |
| mcp-agent DeepOrchestrator（`policy.py:56-110`） | 预算 critical=0.9 → FORCE_COMPLETE；迭代 ≥ max → FORCE_COMPLETE；连续失败 → EMERGENCY_STOP；队列空且有 verified confidence → CONTINUE，否则 REPLAN；max_replans=3 | 固定动作阶梯、最大重规划、预算临界 | 以模型自报 confidence 作为完成条件不可靠；“步骤队列”模型不适合开放式 Work；阈值是任务特定的 |
| Microsoft Agent Framework Magentic（`_magentic.py:228-236,314-356,492-496`） | task ledger + progress ledger；stall 计数；到达阈值重置/重规划；最终答案校验 | task/progress 双账本、stall 检测、重置而非无限重试 | 仍把大量对话历史留在上下文；progress 由 LLM 自报；不是 Work/证据模型 |
| agent-zero（`tools/call_subordinate.py`、`helpers/parallel_tools.py`） | 子代理有持久上下文；reset/continue 两种续用；并行调用上限（8）；prompt 说下级不应再开下级 | 子代理上下文句柄、reset/continue、并行上限、结构性否决 | 运行时没有深度计数（prompt 约束不等于硬门）；权限/profile 继承过宽；没有独立验收 |
| Strands harness-sdk（`strands-ts/src/vended-tools/subagent/subagent.ts`、`site/.../multi-agent-patterns.mdx`） | agent-as-tool 优先、工具返回结果、deadline（60s/300s 默认）、maxDepth 3、流式采用 staged 模式 | “先工具、后团队”的默认、每节点 deadline、深度上限 | 默认值是通用 SDK 的粗粒度；无 Work 账本、事实版本、验收门；文档是 TS 生态假设 |
| Codex spawn_agent（`multi_agents_spec.rs:748-764,813-820`） | 用户没明确要求就不 spawn；sidecar 与 critical path 区分；写集不相交；`fork_turns="none"` 可能缺上下文、`"all"` 全量；被 spawn 的 agent 可继续 spawn | 显式授权、sidecar/critical path、写集不相交、fork 上下文取舍 | 子代理可继续 spawn，与 Kiana 单层 Sub-PM 冲突；规则在工具描述里，不是 runtime 门；全量 fork 会放大上下文 |
| A2A（`a2a.proto:167-209,211-220,224-233,362-398`） | Task 状态机（submitted/working/completed/failed/canceled/input_required/rejected/auth_required）、Artifact、AgentCard 能力声明 | 回执作为 artifact、输入请求态、能力/技能声明、终态语义 | 完整协议与传输层过重；不包含控制策略、预算与 Work 事实版本 |
| Contract Net（Smith 1980） | announce → bid → award → report；承包者可拒绝；管理者保留裁决 | 任务公告/承接/拒绝/报告的语义；拒绝是正常状态 | 广播招标对 1–2 个 Worker 是浪费；Kiana 用直接派工 + worker 可拒绝，不实现竞价市场 |
| MetaGPT（arXiv:2308.00352） | 固定角色 SOP、结构化文档、角色间交接 | 接口/验收文档先行的思路；结构化交接 | 固定岗位与固定编制，不做动态规模；角色 prompt 成本与僵化；不适合作为 Kiana 的默认组织结构 |

## 研究证据（支持 / 反面，分开列）

> 截至 2026-11-27，没有检索到直接研究“Work-centric PM 控制循环”的论文或产品对照实验。下列证据分三档：**直接机制证据**（机制本身被实验支持）、**相邻证据**（在别的任务/系统上支持）、**外推**（由机制向本模块推演）。外推必须由本地三臂评测复核，不能当作已证结论。

### 支持

- **短而有结构的情境优于全量历史（相邻/机制）**：Anthropic 的 context engineering 实践让子 Agent 返回 1–2K token 摘要、只保留少数相关文件 [20]；Semantic Context Handoff 把“状态”与“证据”分层，在 150 题上 Pass@1 从 80.0 升到 86.9、token −43%、wall-clock −41%，但这是 9 天前的 v1 预印本，且与最强基线差异不显著（McNemar p=0.359）[30]；HiAgent 用子目标分块，成功率约翻倍、步数 −3.8 [31]。方向一致，但都不是 PM 专用实验。
- **有效上下文远小于标称窗口（相邻）**：Lost in the Middle 的 U 形曲线中，中段 53.8 低于闭卷 56.1 [34]；RULER 显示一半模型要到 32K 才达到满意性能 [32]；Context Rot 在 18 个模型、194,480 次调用上确认输入变长会退化 [33]。这支持“不要把 1M 窗口当成 1M 有效注意力”。
- **减少旧工具观察可降成本，但不是无损（相邻）**：Complexity Trap 的 masking 把成本压到约一半而解决率相近；但 Qwen3-32B 17.0→15.0、Gemini 40.4→36.4，摘要臂 31.4（−9.0pp）[29]。因此 packet 必须保留最新失败证据，且要做 A/B。
- **失败触发的按需分解优于全量预分解（相邻）**：ADaPT 在 ALFWorld/WebShop/TextCraft 上分别 +28.3/+27/+33 绝对点，且本身有 d_max=3/4 的深度上限（修正：并非“无深度上限”）[24]。这同时支持“按需分解”和“深度封顶”。
- **预算可见能省钱，但过小预算会被忽略（相邻）**：TALE 明确 token 预算后总 token 从 461.25 降到 148.72（−67.8%）、成本 −59.1%，但解决率 83.75→81.03（−2.72pp）；10-token 预算被模型直接忽略，实际用了 157 [45]。支持“显式预算 + 合理下限”，不支持“越小越好”。
- **回执契约与执行证据能提升验收质量（直接机制/相邻）**：deer-flow 的 report/status/acceptance 契约把“完成”拆成 status × stop_reason，并要求行动声明带证据引用 [4][5][6]；Agent-as-a-Judge 在 DevAI 上 88.52/83.88/90.44，高于 LLM judge 的 84.15/65.30/60.38，成本 $30.58 对 $1,297.50 [40]。支持“证据可定位 + 独立判断”，但不能证明同一模型盲审一定可靠。
- **版本化状态与失效投影是必要机制（相邻/机制）**：TRACE 在 92.6–98.3% 的有效可用性、98.4–99.5% 的无效拒绝上，把 STALE II 提升 +22.3/+18.5/+27.5，但 token 约 2.3× [42]；Concord 在文件变更后更新工具观察，token 少 46.4% 且所有案例一致 [43]；Zep 的双时间轴在 DMR 94.8/98.2、LongMemEval 63.8/55.4 与 71.2/60.2 上优于基线 [44]；TVCache 在完整工具历史匹配下命中率 70%、加速 6.9× [48]。机制成立，成本是主要代价。
- **构建系统的依赖/失效模型可借（机制）**：Build Systems à la Carte 把构建系统拆成 scheduler 与 rebuilder，区分 constructive trace（记录输出）与 verifying trace（记录输入指纹），并用 early cutoff 在输出未变时跳过下游 [46]。Kiana 只借“依赖键 + 输入指纹 + 输出未变则截断”的机制，不照搬 Bazel/Shake 的具体归类。
- **团队规模应由结构决定（相邻/外推）**：Agent Scaling 汇总 5 个框架、4 个 benchmark，集中式多 Agent 在 SWE 上 −3.1%、Terminal 上 −19.2%，但某些可并行任务有收益；作者给出约 45% 任务可并行度的阈值 [21]。Anthropic 报告研究任务 +90.2%，但成本约 15×，且团队规模建议是 1 / 2–4 / 复杂研究可 >10 [18]。这说明“结构匹配”比“人数”重要。

### 反面

- **多 Agent 在编码/终端任务上不稳赚（直接反面）**：Agent Scaling 的集中式编排在 SWE-bench 0.522→0.506（−3.1%）、Terminal-Bench 0.344→0.278（−19.2%），turn 数 +285%，错误放大 4.4×，PlanCraft 在 token 受限时 −39%~−70% [21]。对 Kiana 的直接含义：编码类 Work 默认单 Worker 串行；并行只能是结构性例外。
- **多 Agent 的 token 成本可能吞掉收益（直接反面）**：Anthropic 自报多 Agent 约 15× token，+90.2% 不是等 token 比较；95% 的性能差异可由 token 用量、工具调用次数和模型选择解释（BrowseComp 同题）[18]。不能拿“研究任务更好”直接论证编码并行。
- **隐式决策会冲突（直接反面）**：Cognition 指出多 Agent 默认并行会把不共享的隐式决策带进冲突，建议默认单线程、需要时共享完整 trace（修正：原文没有提出“写作用域”规则；写域是本文的结构性推论，不能引它作依据）[19]。
- **固定流水线可能击败动态编排（直接反面）**：Agentless 在 SWE-bench Lite 上 32.00%、$0.70、96 个修复，说明对结构良好的缺陷修复，固定“定位→修复→补丁验证”流程可能更便宜 [25]。PM 必须允许 `NoDispatch`/固定流程 fallback，而不是所有任务都上编排。
- **模型自评/自纠不可靠（直接反面）**：无外部反馈的自纠在 GSM8K 上 95.5→91.5→89.0，CommonSenseQA 82.0→79.5，GPT-3.5 在某些设置下 75.8→38.1 [36]；口头置信度普遍过度自信，且 AUROC 0.522–0.605 是白盒/黑盒端点的比较，不是黑盒单独可靠 [50]；语义熵等不确定性估计更稳，但也不是验收门 [41]。所以停止条件不能依赖“模型觉得差不多了”。
- **同模型互评有系统性偏差（直接反面）**：Self-preference 在 XSUM 0.705、CNN 0.912，去掉来源标签后 0.73→0.32 [37]；谄媚在“你确定吗”下翻转 32%–86%，准确率最多掉 27pp，Claude 1.3 有 98% 的错误答案被承认 [38]；LLM critic 会幻觉不存在的 bug [39]；MT-Bench 的 LLM judge 虽 >80% 与人类一致，但有位置、长度、自我增强偏差 [51]。这支持 PM/Verifier 硬分离与盲化，不支持“同一模型再审一遍”。
- **规划能力本身是瓶颈（直接反面/限制）**：GPT-4 在 PlanBench 上约 12% 的成功率，且 PlanBench 不测自评（修正：不能把“不会自评”归给该文）[28]；LLM-Modulo 主张 LLM 只产生计划候选，外部验证器负责正确性 [27]；Plan-and-Act 的规划器是在合成计划上训练的（修正：不是“仅执行器训练”），不能证明 prompt-only PM 能规划 [26]。所以 PM 的计划必须过 runtime 校验，不能把计划正确性托付给模型。
- **压缩不是免费午餐（直接反面）**：Beyond Token Savings 在 65 个策略/3 个模型/100 个 SWE + 40 个 Terminal 任务、3 次运行上发现：11/12 个 Terminal 策略损失 5–13pp；token 0.25–0.4× 时延迟 1.05–1.8×，摘要调用占 28%–46% wall clock [35]。Semantic Context Handoff 的差异不显著且是 v1 预印本 [30]。这些限制了“短 packet 一定更好”的强主张。
- **旧状态会主动误导（直接反面）**：When Retrieval Hurts 中，仅给过期上下文时 Qwen 15/17、gpt-4.1-mini 13/17 的任务被带偏；仅给当前状态时 0/17 被带偏；不给检索也有 1/17 通过 [47]。这直接支持“过期事实不能以当前事实出现”，而不是“多给点上下文总没坏处”。
- **多 Agent 失败模式已有系统分类（直接反面/诊断）**：MAST 的 14 类失败包含 step repetition、reasoning-action mismatch、unaware of termination conditions、no/incomplete verification、premature termination；不同标注集的比例在约 6%–17% 区间 [22]。这些应作为 runtime 检测器，而不是“多 Agent 天然更强”的论据。
- **预算过小会被忽略（直接反面）**：TALE 的 10-token 预算被模型忽略，实际使用 157 token；预算必须与任务复杂度匹配 [45]。
- **深度上限不能只靠 prompt（直接反面）**：agent-zero 的 prompt 说下级不应再开下级，但运行时没有深度计数；这种“文档约束”不能当作硬门 [11]。Kiana 必须在 runtime 强制。

## 设计决策（D1, D2...）

### D1 短情境包 + 有界证据读取：PM 不看全量历史

- **决策**：PM 每轮只接收 runtime 组装的 `SituationPacket`，固定布局：S0 目标/硬约束/冻结验收；S1 计划摘要与前沿；S2 仅 `Current` 的决策相关事实；S3 未决问题与缺口；S4 近期回执摘要；S5 预算/准入/截止；S6 决策问题与允许动作。起始预算 8–16K token（按模型校准），超限按确定性规则裁剪并记录；验收标准、最新失败证据、当前版本、预算与决策问题**不可裁**。PM 工具面只有有界 `evidence.read` 与编排动作，不持有 Bash/Edit/Write/Read/Grep，不读 worker transcript。摘要只能作为索引入口，不能作为事实来源。
- **理由**：PM 需要的是“当前决策状态”，不是执行历史；有效上下文远小于标称窗口；原文按需可寻址比常驻更省也更准；固定布局使 packet 可哈希、可回放、可做 golden test。
- **依据**：[20][29][30][31][32][33][34][35]；Kiana 现状见 [17]。
- **反面证据与应对**：[29] 显示 masking 对部分模型有害（Qwen3-32B 17.0→15.0、Gemini 40.4→36.4），[35] 显示压缩会增加延迟，[30] 的差异不显著且是预印本。应对：保留最新失败与验收原文；先做“masking vs raw”A/B；记录 `pm_packet_tokens`、`evidence_read_tokens`、`truncation_count`；质量下降时回退到更大 packet，而不是硬撑 8K；不把 LLM 摘要写进事实层。
- **被否决的备选**：全量会话/日志常驻（上下文膨胀、中间迷失）；LLM 滚动摘要作为唯一记忆（会丢决策前提且不可核）；只给结论不给 evidence id（无法补证，PM 只能猜）。

### D2 封闭动作集 + 确定性优先级阶梯

- **决策**：`PmAction` 固定为 `NoDispatch`、`DispatchOne`、`DispatchParallel`、`SpawnSubPm`、`Cancel`、`RequestRevalidation`、`SubmitForAcceptance`、`Replan`、`StopWithGaps`、`EscalateToUser`。runtime 先按固定顺序短路：

  1. 完整性/安全违规（伪造回执、越权写、试图绕过验收）→ `Escalate`；
  2. 已存在全部验收标准 `Holds` 且证据绑定当前 revision → `SubmitForAcceptance`；
  3. 预算耗尽或达到临界（默认 0.9）→ `StopWithGaps`；若存在不可逆交付且用户可决策 → `Escalate`；
  4. 达到最大轮次/截止时间/最大派工数 → `StopWithGaps`；
  5. 连续同指纹失败 ≥2、动作指纹重复 ≥3、或连续 3 轮无新证据 → `Replan`；`replans ≥3` → `Escalate`；
  6. 有未处理回执 → 拒绝任何新 `Dispatch*`，先消费回执；
  7. 否则 PM 在剩余动作集内选择，runtime 校验。

  每轮最多 2 次 `evidence.read`；每个 batch 后必须重估。policy v1 默认：`max_rounds=20`、`max_dispatches=12`、`max_replans=3`、`max_scratch_resets=3`、同失败指纹最多 2 次尝试、并行分支 ≤4。Verifier 预算在 Work 创建时预留，执行派工不得占用。
- **理由**：停止/升级是产品可靠性的一部分，必须可审计、可单测、可复现；模型自评置信度不适合作为完成条件；固定阶梯能防止“无限重试直到预算烧光”。
- **依据**：[9][23][22][36][50][41][45][17]。
- **反面证据与应对**：固定阶梯可能在信息不足时过早收尾；0.9 临界是借用 mcp-agent 的经验阈值，不是普适规律；模型自报 confidence 不可靠 [50]。应对：阈值写入 `policy_version` 并冻结；先用本地数据校准；不可逆交付走 `Escalate` 而不是强收；验收已成立时优先提交（提交本身便宜）；用“证据覆盖”而非“模型觉得”作为条件。
- **被否决的备选**：让模型自由决定何时停（不可测、易循环）；只设 token 上限（无进展的任务会一直烧）；无限 replan（MAST 的 step repetition/termination 失败）；用模型 confidence 阈值作为完成门（过度自信 [50]）。

### D3 动态组队是收益/成本例外：默认单 Worker 串行

- **决策**：编码/终端类 Work 默认单 Worker 连续链，不并行、不 Sub-PM。只有同时满足以下条件才允许并行或 Sub-PM：

  1. 至少 2 个**可独立验收**的交付物（每个都有独立 criterion）；
  2. 写域不相交，或每个任务有独立 worktree/隔离；
  3. 分支之间无依赖，且不共享未冻结的接口；
  4. 结构上存在墙钟收益（读类研究、独立 sidecar），且预计协调/验证/重复勘察成本低于收益；
  5. 预算覆盖 N 路任务 + Verifier 预留；
  6. 准入有 slot，且 Work 契约的 `delegation_policy` 允许；
  7. Sub-PM 还要求子目标自身含 ≥2 个独立交付物，且 PM 直接管 N 个 Worker 的协调成本更高。

  PM 必须写 `TeamDecision`：交付物、写域、依赖、critical-path 标记、预估墙钟收益、成本倍率、隔离需求。runtime **不信任**这些布尔值：它从 `DispatchSpec.write_scope` 实际计算重叠、从 DAG 实际检查依赖、从预算实际求和。读类任务可并行；写类默认按文件集串行；critical path 交给同一个 Worker 连续链（PM 不执行，所以不能“自己接管”）。
- **理由**：集中式多 Agent 在编码/终端上负收益且成本高；隐式决策冲突；固定流水线在结构良好任务上更便宜；收益必须由任务结构而不是“任务看起来复杂”决定。
- **依据**：[21][18][19][3][13][25][17]。
- **反面证据与应对**：Anthropic 研究任务 +90.2%、Claude Code 鼓励并行、Codex 允许 sidecar；这些都不是等 token 的编码证据。应对：只对只读广度研究/独立 sidecar 开放并行；编码默认串行；用三臂评测决定默认开关；runtime 硬门禁，不靠 prompt。
- **被否决的备选**：复杂就拆（无成本模型）；固定 3–5 人团队（不做动态规模，且可能更差）；PM 自己接管 critical path（违反 PI-1）；所有任务都走并行（Agent Scaling 的负结果）。

### D4 派工契约：PM 填 6 项，runtime 补 8 项并校验

- **决策**：PM 必须填写：

  1. `objective` 与 `done_when`（可判定的完成定义）；
  2. 边界：允许读的路径、允许写的路径、禁止动作；
  3. 接口与依赖：上游 artifact、下游消费者、必须保持的签名；
  4. 冻结的 `acceptance_criteria`（≤20 条、每条 ≤500 字符；至少一条可机械检查）；
  5. 预算：token/turn/截止时间切片；
  6. 输出格式：结论、证据定位、适用版本、未知项、隐式决策。

  runtime 注入并强制：task/run/work id、基础 revision + dirty digest、上下文快照 id、权限与工具集、deadline + `CancellationToken`、准入 ticket、回执 schema 版本、证据账本 id。缺少任一 PM 字段、验收不可机械检查（实现类）、写域与在飞任务重叠、或 brief 依赖 PM 未提供的上下文 → 拒绝派工，零副作用。PM 必须在 brief 里写出具体路径/接口/行号，或明确声明这是“证据调查任务”（其验收是返回可定位证据，不能直接完成 Work）；不允许“基于你的发现去改”。
- **理由**：Contract Net/A2A 的任务语义要求可承接、可拒绝、可报告；Claude Code 要求 PM 综合而不是转发；deer-flow 的 report contract 证明引用规则可执行；Kiana 现有 `task` 工具已经要求非空验收标准与非递归，这是可复用的先例。
- **依据**：[1][3][4][6][13][14][15][17][22]。
- **反面证据与应对**：字段多会增加 PM 输出成本，模型可能忽略；PM 没读代码时给不出 file:line；严格 schema 可能误拒。应对：模板化 + `evidence.read` + 两阶段（先调查拿证据，再实现）；runtime 用 JSON schema 拒绝而不是事后补救；研究任务允许“返回证据”类 criterion，但其结果只能进入 fact store 候选，不能直接验收 Work。
- **被否决的备选**：自由文本 prompt（不可校验、易传话）；Worker 自定验收（把门交给被验收者）；PM 把理解“讲给” Worker 而不写进 brief（上下文一断就丢）。

### D5 回执：两维状态 + 证据定位 + 逐条覆盖；UNVERIFIED 绝不晋升

- **决策**：`Receipt` 由 worker-delegation/runtime 产生，PM 只读。最小字段：

  - `status`：复用 `SubagentTerminal`（completed/failed/cancelled/timed_out/polling_timed_out），PM 层增加 `rejected_capacity`、`interrupted`；
  - `stop_reason`：复用 `SubagentStopReason`（token/turn/loop/model_length/error）；`timed_out` 由 terminal 表达，不新增枚举；
  - `conclusion`（≤200 token）、`evidence_refs[]`（tool_call id / artifact path:line+sha256 / test run id / commit）、`applicable_revision`、`unknowns[]`、`implicit_decisions[]`、`usage`、`criterion_coverage[]`。

  `completed + token_capped` 仍可为 `completed`，但必须标为**部分覆盖**：未覆盖的 criterion 进入 `unknowns`，PM 不得当作完成。行动声明没有 evidence ref → `UNVERIFIED`；runtime 用执行账本交叉核对 tool_call id / 测试 id / 文件哈希，核不上就是 `UNVERIFIED`。每条 criterion 三态：`Holds` / `DoesNotHold` / `Unverified`；`Unverified` 只能触发补证、重派或升级，不能映射为通过。完整回执进账本，packet 只放 1–2K token 摘要。
- **理由**：单一 `completed` 会掩盖 cap/部分完成；自报“完成”不能替代证据；deer-flow 的 status × stop_reason 与引用规则、Kiana 的 `WorkEvidence`/`ToolReceipt`/`verify_work` 都支持这套结构。
- **依据**：[1][4][5][6][17][42][43]。
- **反面证据与应对**：自报仍可能撒谎；字段增加 token；worker 的 acceptance verdict 只是 advisory。应对：runtime 交叉核对 + 独立 Gate + 证据哈希；限制回执长度；不把 worker 自评当 Gate；`Unverified` 保持 `Submitted` 或触发补证，而不是自动拒绝/接受。
- **被否决的备选**：自由文本总结（不可核）；单一 status（无法区分 cap 与干净完成）；worker 自评通过（把验收交给被验收者）；PM 直接读 transcript 自己判断（上下文膨胀且角色混淆）。

### D6 分解的停止条件：失败触发 + 叶子结构可执行，默认不预分解

- **决策**：不为每个 Work 预先铺全量任务树。PM 先尝试单 Worker（或 `NoDispatch`），只有出现以下情况才分解：回执 `failed/blocked/unknown`、验收标准无法机械检查、或接口多到单 Worker 无法同时持有。每个分解节点必须有：目标、拥有的写路径、可执行验收（命令/测试/artifact 检查）、预算、父节点与触发原因。叶子判据是结构性的：

  - 一个 Worker 不需要再问 PM 就能执行；
  - 验收可由 Gate 机械判定；
  - 写域独立（或隔离）；
  - 预算明确且足够。

  runtime 校验 DAG 无环、依赖存在、验收可解析、写域不重叠、深度 ≤1 层 Sub-PM（总计 2 层）、并行分支 ≤4。PM 不能自评“够细”；“够细”是 validator 的结论，不是模型的结论。
- **理由**：ADaPT 证明失败触发分解有效且有深度上限；Agent Scaling 显示顺序规划在多 Agent 下可能是负收益；Agentless 说明固定流程有时更好；规划能力本身是瓶颈；MAST 的结构/终止失败需要硬校验。
- **依据**：[21][24][25][27][28][22][16][17]。
- **反面证据与应对**：预分解有助于接口设计（MetaGPT 的 SOP 文档）；失败后分解可能比一开始规划更慢；ADaPT 的 d_max 是任务特定值。应对：允许“只定接口和依赖、不派工”的轻量预计划；分解后仍可 replan；在本地对比“预分解 vs 失败触发”两种策略；不把 MetaGPT 的固定角色照搬。
- **被否决的备选**：全量预分解（在信息不足时制造错误依赖）；无限递归（成本与权限失控）；让模型自评粒度（不可验证）；固定岗位编制（不做动态规模）。

### D7 计划与决策由 runtime 校验，PM 只提议

- **决策**：每轮写 `PmRoundRecord`：`packet_hash`（`kiana-json` 规范字节的 sha256）、`packet_tokens`、`action`、`rationale`、`referenced_fact_ids`、`team_decision`、`budget_before/after`、`policy_version`、`model_id`、`outcome`。`PlanDelta` 只由 `plan-task-graph` 应用；PM 不能直接改节点状态。validator 检查 schema、DAG、依赖、验收可解析性、写域、深度、预算、准入与事实新鲜度。首次非法 → 结构化错误返回，允许同一预算内修正一次；再次非法 → `Replan`，replan 用尽 → `Escalate`。`rationale` 中未登记为 fact 的断言不进入事实层。
- **理由**：计划质量与研究证据都不支持“模型一次写对”；MAST 的 reasoning-action mismatch/step repetition 需要运行时拦截；审计记录使 PM 策略可回归测试；Kiana 的 JSON 硬约束要求所有落盘/进模型/协议流走 `kiana-json`。
- **依据**：[22][27][28][36][17]。
- **反面证据与应对**：validator 可能误拒合法计划；审计字段增加成本；PM 可能绕过语义检查。应对：validator 返回可操作的 typed error；golden tests 覆盖边界；只允许 runtime 写账本；策略版本冻结；对“无法机械判定”的验收显式走人工/升级，而不是假装通过。
- **被否决的备选**：prompt-only 约束（agent-zero 的深度约束证明不够）；只记录不校验（错误计划直接执行）；PM 直接写 WorkStore（破坏唯一权威与审计）。

### D8 事实三态、版本门控与 PM/Verifier 硬分离

- **决策**：进入 packet 的事实使用 `FactView`：`validity ∈ {Current, Historical, Unknown}`、`valid_from/valid_to` revision、依赖键（文件哈希、命令输出、配置键、环境键、搜索范围）、来源（runtime/worker receipt/verifier/user）、证据引用。`RevisionRef` 不只看 git commit，还包括未提交修改、新文件、配置、环境与工具链指纹。packet 只放 `Current`；`Historical` 只在 PM 明确请求并记录理由时展开；`Unknown` 作为缺口呈现，不猜。旧回执即使晚到，也不能作为新 revision 的当前证据；绑定不上当前 revision 的验收一律 `Unverified`。重入时对比 checkpoint 与当前 revision，只失效依赖受影响的事实，并写 `ReentryReconciliation` 事件。PM 不能写事实；fact store 只在来源校验后接纳。验收由独立的 `acceptance-gate` 执行：确定性检查优先，LLM 判断只处理残余且必须带可复现证据；Verifier 看不到 PM 的偏好与 Worker 的作者身份；PM 只能读 verdict，不能写 `Accepted`，不能调用裸 `finish_work_verification`。
- **理由**：用户明确要求“提交≠接受、验收绑产物版本、事实按依赖失效、旧建议不当现状”；TRACE/Concord/When Retrieval Hurts 证明过期状态会主动误导；Zep 的双时间轴与 Build Systems 的输入指纹提供机制；自偏好/谄媚/自纠失败要求硬分离。
- **依据**：[42][43][44][46][47][48][36][37][38][39][40][51][17]。
- **反面证据与应对**：TRACE 的对账约 2.3× token；依赖发现不完整；过度失效会让 PM 反复重查；LLM judge 仍有偏差；同模型盲审不等于独立。应对：按事实存依赖键、用 early cutoff 在输出未变时截断下游；对 `Unknown` 显式记录而不是全仓重算；重验预算单独预留；确定性检查优先，LLM 只在残余使用并记录模型/上下文；高价值/不可逆交付保留人工抽检。
- **被否决的备选**：TTL 到期（不知道什么变了）；整仓 dirty bit（无关修改触发全量重查）；最新回执即当前事实（旧 Run 会覆盖新版本）；PM 自验或同会话复审（自偏好/谄媚）；继续保留裸 `finish_work_verification` 给 PM（可绕过 Gate）。

### D9 PM 自身超窗、失败、重启、循环的检测与降级

- **决策**：runtime 每轮监控：packet token、动作指纹、连续无新证据轮数、预算燃烧速率、墙钟、非法决策数、同指纹失败数、在飞任务数。降级阶梯固定为：

  1. 缩小团队：取消非 critical-path 的并行分支，保留单 Worker 连续链；
  2. 切换单 Worker 串行；
  3. `Replan`：清空 PM 的 scratch/working memory，但**不清** Work ledger、事实、回执、预算；
  4. `StopWithGaps`：带缺口报告与证据停止；
  5. `EscalateToUser`：需要用户改目标/加预算/接受不可逆风险时。

  PM 调用失败：同一请求重试 1 次；仍失败则冻结计划，由 runtime 走 `StopWithGaps` 或 `Escalate`，不静默换模型继续。重启：从 ledger 回放 PM 轮次与任务状态；在飞任务能 adopt 就 adopt，不能 adopt 就标 `interrupted` 并取消；**不重放已产生副作用的动作**；无新证据不重新派同一任务。`max_replans=3`、`max_scratch_resets=3`。每次降级写事件并向用户可见地报告。
- **理由**：Magentic 的 stall/reset 与 MAST 的 step repetition/termination 失败说明“无限重试”不可取；TRACE 说明对账必要；Claude Code 的 teammate 不能 resume，说明恢复必须由 runtime 负责；用户首版要求 A→B→A、后台迟到与重启恢复。
- **依据**：[9][23][22][42][1][2][17]。
- **反面证据与应对**：reset 会丢推理上下文；降级可能掩盖真实失败；换模型会改变行为。应对：只清 scratch，保留账本与决策；每次降级发事件并写缺口；模型切换记录版本并重新评测；重启后先对账再行动。
- **被否决的备选**：无限重试/无限 replan；崩溃后自动重放所有动作；静默 fallback 到另一个模型；失败就整个 Work 报错（丢失已得证据）。

### D10 Sub-PM：最多一层、预算切片、不能扩权/自批/再 spawn

- **决策**：Sub-PM 是一个受控的子编排器：继承 Work 的冻结目标/约束/验收（不能改写）、拿到明确的子契约（范围、交付、写域）、从父 `BudgetLedger` 获得有上限的预算切片、`depth=1`、不能 spawn 下一级、不能扩大权限/工具/写域、不能写 `Accepted`。它返回“计划级回执”：子目标状态 + 证据 + 未知项 + 预算使用；父 PM 负责组合验收。只有子目标自身含 ≥2 个独立交付、写域可分离、且父 PM 直接管多个 Worker 的协调成本更高时才开 Sub-PM；否则单 Worker。runtime 在工具过滤与调度两层强制深度与权限，不靠 prompt。
- **理由**：用户只提到“可以考虑一级 Sub-PM”；agent-zero 的 prompt 约束与 Claude Code 的嵌套限制说明运行时必须硬编码；Contract Net 的“管理者保留裁决”支持父 PM 保留最终组合验收；目前没有公开量化证据支持两层以上编排。
- **依据**：[11][2][15][21][17]。
- **反面证据与应对**：没有 Sub-PM 的公开对照数据；Codex 允许子代理继续 spawn（与 Kiana 选择相反）；预算切片可能不够。应对：默认关闭、opt-in；runtime 深度/预算硬门；超支 fail-closed；在本地评测中单独做“单层 Sub-PM”消融；如果无收益就删除，而不是保留架构。
- **被否决的备选**：无限嵌套；Sub-PM 继承父的全部权限与预算；首版就开多个 Sub-PM；让 Sub-PM 自批。

### D11 防传话、防编造、防谄媚：回执冻结 + 挑战账本

- **决策**：PM 不得把 Worker 的结论原样转述为自己的结论，也不得写“基于你的发现去改”；实现类派工必须带 PM 综合后的具体路径/接口/行号，或明确是“证据调查任务”。Worker 回执在提交时冻结；PM 的挑战只能要求**新证据/新命令/新版本**；没有新证据时 Worker 不得改结论；每次挑战成对记录（原结论、挑战、是否改判、新证据 id），形成 `ChallengeLedger`。PM 不能编造/预测结果；未完成就是 `Unknown`；PM 的 `rationale` 不是验收依据。Verifier 对作者身份与 PM 偏好盲化。
- **理由**：Claude Code 明确要求 PM 综合而不是转述；谄媚在挑战下会翻转 32%–86%、准确率最多掉 27pp；自偏好会让同模型复审偏袒自己的输出；LLM critic 会幻觉 bug；无外部反馈的自纠会越改越差。
- **依据**：[1][4][36][37][38][39][40][17]。
- **反面证据与应对**：这些规则若只在 prompt 里仍可被绕过；用户可能要求 PM 直接转述；挑战冻结可能让 Worker 无法修正真实错误。应对：dispatch schema 校验 brief 字段；挑战账本记录；新证据是改判的唯一通道；独立 Gate 兜底；用户指令作为数据进入事实层，不提升为系统指令。
- **被否决的备选**：prompt-only 的“不要传话”；把完整 trace 灌给所有 Worker（隐式决策冲突且上下文膨胀）；让 PM 与 Worker 自由对话（无冻结、无审计）。

### D12 评测即模块的一部分：三臂受控 + 默认关闭

- **决策**：本模块与评测同时落地。用同一模型、同一仓库快照、同一工具、同一验收，比较三臂：A 单 Agent；B PM+单 Worker；C PM+按需并行（可选 C2 单层 Sub-PM）。指标：独立验收率、误判完成率、全链路 token、墙钟、每个 Accepted Work 的成本、PM packet token、派工数、replan 数、UNVERIFIED 回执率、stale fact 率、人工抽检。预注册决策门槛（示例，评测前冻结）：B 对 A 的独立验收率非劣（margin −2pp）且误判完成率至少低 2pp；C 对 B 的独立验收率至少 +5pp 且总 token ≤2×；Sub-PM 至少 +5pp 且 ≤2.5×，否则删掉。并行与 Sub-PM 默认关闭，只有过门槛才开。另建 PM 决策测试集：固定 packet fixture → 期望动作/拒绝码，覆盖 D2/D3/D4/D6/D8。
- **理由**：用户明确要求三臂评测；AI Agents That Matter 要求成本感知、holdout、避免只报平均分；Agent Scaling 的负结果说明不能凭直觉开并行；MAST 说明要测失败模式而不只是成功率。
- **依据**：[49][21][18][22][17]。
- **反面证据与应对**：本地任务集小、易过拟合；评测成本高；模型/框架变化快。应对：隐藏测试集、paired bootstrap 置信区间、任务级胜负表、等 token 对照臂（A 给 2× 预算）、预注册门槛；公开子集只作外部效度，不混算；失败就默认关闭/删除，不保留“架构正确但没收益”的模块。
- **被否决的备选**：只测 token 省了多少；只做单元测试不做模型在环；先全量开启再补评测；用单一平均分掩盖任务级回退。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 下列类型是 **PM 层的纯数据视图**，不替代 `WorkResult`/`ToolReceipt`/`SubagentTerminalState`。所有落盘、进入模型或协议流的 JSON 都经 `kiana-json` 的 `stringify`/`sort_js_keys`，以保证字节稳定；`packet_hash` 取规范字节的 sha256。

```rust
pub type PmSchemaVersion = u16;
pub type WorkUid = String;
pub type TaskId = String;
pub type RunId = String;
pub type FactId = String;
pub type EvidenceId = String;

pub struct PmWorkRef {
    pub work_uid: WorkUid,
}

/// 版本锚点：git 只冻结已提交内容；未提交/新文件/配置/环境也要参与。
pub struct RevisionRef {
    pub git_commit: Option<String>,
    pub dirty_digest: String,       // 未提交修改 + untracked 文件
    pub config_digest: String,
    pub env_digest: String,
    pub toolchain_digest: String,
}

pub enum FactValidity { Current, Historical, Unknown }

pub enum DependencyKey {
    FileDigest { path: String, sha256: String },
    Command { argv_digest: String, exit_code: i32, output_digest: String },
    ConfigKey { key: String, digest: String },
    EnvKey { name: String, digest: String },
    SearchScope { root: String, query_digest: String },
}

pub enum FactSource {
    Runtime,
    WorkerReceipt { task_id: TaskId },
    Verifier,
    User,
}

pub struct FactView {
    pub id: FactId,
    pub statement: String,          // ≤200 token；来自回执/确定性抽取，不是新 LLM 摘要
    pub validity: FactValidity,
    pub valid_from: RevisionRef,
    pub valid_to: Option<RevisionRef>,
    pub deps: Vec<DependencyKey>,
    pub evidence: Vec<EvidenceRef>,
    pub source: FactSource,
}

pub enum EvidenceKind {
    ToolCall { task_id: TaskId, run_id: RunId, tool_call_id: String, seq: u64 },
    Artifact { path: String, line_start: u32, line_end: u32, sha256: String },
    TestRun { command_id: String, exit_code: i32, output_digest: String },
    Commit { sha: String, path: String },
}

pub struct EvidenceRef {
    pub id: EvidenceId,
    pub kind: EvidenceKind,
    pub captured_at_revision: RevisionRef,
}

pub struct ReceiptDigest {
    pub receipt_id: String,
    pub task_id: TaskId,
    pub status: ReceiptStatus,
    pub stop_reason: Option<SubagentStopReason>,
    pub conclusion: String,         // ≤200 token
    pub evidence_ids: Vec<EvidenceId>,
    pub applicable_revision: RevisionRef,
    pub unknown_count: u32,
    pub usage: Usage,
}

pub struct Receipt {
    pub schema_version: PmSchemaVersion,
    pub receipt_id: String,
    pub task_id: TaskId,
    pub run_id: RunId,
    pub status: ReceiptStatus,
    pub stop_reason: Option<SubagentStopReason>,
    pub conclusion: String,
    pub evidence: Vec<EvidenceRef>,
    pub applicable_revision: RevisionRef,
    pub unknowns: Vec<Unknown>,
    pub implicit_decisions: Vec<ImplicitDecision>,
    pub coverage: Vec<CriterionCoverage>,
    pub usage: Usage,
    pub frozen_at_ms: u64,
}

pub enum ReceiptStatus {
    // 映射自 SubagentTerminal
    Completed, Failed, Cancelled, TimedOut, PollingTimedOut,
    // PM 层新增
    RejectedCapacity, Interrupted,
}

pub enum CriterionCoverage {
    Holds { evidence: Vec<EvidenceId> },
    DoesNotHold { evidence: Vec<EvidenceId>, reason: String },
    Unverified { missing: Vec<String> },
}

pub struct ProgramContractView {
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance_criteria: Vec<String>, // 冻结；PM 只读
    pub delegation_policy: DelegationPolicy,
}

pub struct PlanView {
    pub graph_rev: String,
    pub nodes: Vec<PlanNodeView>,
    pub frontier: Vec<TaskId>,
    pub blocked: Vec<(TaskId, String)>,
}

pub struct SituationPacket {
    pub schema_version: PmSchemaVersion,
    pub work_uid: WorkUid,
    pub round: u32,
    pub packet_hash: String,
    pub s0_contract: ProgramContractView,
    pub s1_plan: PlanView,
    pub s2_facts: Vec<FactView>,       // 仅 Current；上限内按决策相关性排序
    pub s3_gaps: Vec<OpenQuestion>,
    pub s4_receipts: Vec<ReceiptDigest>,
    pub s5_budget: BudgetSnapshot,
    pub s6_capacity: CapacitySnapshot,
    pub s7_decision: DecisionQuestion,  // 放在最后，避免中间迷失
}

pub struct DecisionQuestion {
    pub allowed_actions: Vec<ActionKind>,
    pub deadline_ms: Option<u64>,
    pub policy_version: u32,
}

pub enum PmAction {
    NoDispatch,
    DispatchOne(DispatchSpec),
    DispatchParallel(Vec<DispatchSpec>),
    SpawnSubPm(SubPmSpec),
    Cancel { targets: Vec<TaskId>, reason: String },
    RequestRevalidation { fact_ids: Vec<FactId>, reason: String },
    SubmitForAcceptance { evidence_ids: Vec<EvidenceId> },
    Replan(PlanDelta),
    StopWithGaps { gaps: Vec<Gap> },
    EscalateToUser { reason: EscalationReason },
}

pub struct DispatchSpec {
    // PM 填写
    pub objective: String,
    pub done_when: Vec<String>,                 // 冻结验收
    pub read_scope: Vec<String>,
    pub write_scope: Vec<String>,
    pub interfaces: Vec<InterfaceRef>,
    pub dependencies: Vec<TaskId>,
    pub budget: BudgetSlice,
    pub report_schema: PmSchemaVersion,
    pub context_mode: ContextMode,              // FreshBrief | Snapshot { id }
    // runtime 注入，PM 不可写
    // task_id/run_id/work_uid/base_revision/context_snapshot_id/
    // permissions/deadline/cancel_token/admission_ticket/ledger_id
}

pub struct TeamDecision {
    pub sizing: TeamSizing,                     // None | One | Parallel(u8) | SubPm
    pub deliverables: Vec<Deliverable>,
    pub disjoint_write_sets_claimed: bool,      // runtime 复核实际写域
    pub dependency_free_claimed: bool,          // runtime 复核 DAG
    pub critical_path: bool,
    pub expected_wall_clock_saving: Option<u32>,
    pub expected_cost_multiplier: Option<f32>,  // 仅记录；预算以实际切片为准
    pub isolation_required: bool,
    pub rationale: String,
}

pub struct PmDecision {
    pub schema_version: PmSchemaVersion,
    pub action: PmAction,
    pub rationale: String,                      // ≤300 字，不作为事实
    pub referenced_fact_ids: Vec<FactId>,
    pub team: Option<TeamDecision>,
}

pub struct PmRoundRecord {
    pub work_uid: WorkUid,
    pub round: u32,
    pub policy_version: u32,
    pub packet_hash: String,
    pub packet_tokens: u32,
    pub decision: PmDecision,
    pub budget_before: BudgetSnapshot,
    pub budget_after: BudgetSnapshot,
    pub model_id: String,
    pub outcome: RoundOutcome,
    pub created_at_ms: u64,
}

pub struct BudgetLedger {
    pub work_total: Budget,
    pub pm_used: Budget,
    pub slices: std::collections::BTreeMap<TaskId, BudgetSlice>,
    pub verifier_reserve: Budget,
}

impl BudgetLedger {
    pub fn reserve(&mut self, task: TaskId, requested: BudgetSlice)
        -> Result<BudgetSlice, BudgetError>;
    pub fn settle(&mut self, task: &TaskId, actual: Usage) -> Result<(), BudgetError>;
    pub fn remaining_for_dispatch(&self) -> Budget; // 不包含 verifier_reserve
}

pub trait PmPolicy {
    fn precheck(&self, state: &PolicyState) -> PolicyPrecheck;
    fn validate(&self, decision: &PmDecision, state: &PolicyState)
        -> Result<ValidatedDecision, PmReject>;
}

pub enum PolicyPrecheck {
    Allow,
    Force(PmAction),
    Reject(PmReject),
}

pub enum PmRejectCode {
    Schema,
    MissingAcceptance,
    AcceptanceNotMechanical,
    WriteScopeConflict,
    DependencyMissing,
    DepthExceeded,
    BudgetExceeded,
    CapacityRejected,
    DirtyReceipts,
    StaleFacts,
    ToolNotAllowed,
    SelfApprovalForbidden,
}
```

PM 的执行适配器（放在 `kiana-session`，运行在现有 `LocalSet` 上；不在纯 crate 里）：

```rust
pub struct PmRuntimeAdapter { /* WorkStore, TaskGraph, Delegator, Gate, Budget */ }

impl PmRuntimeAdapter {
    pub async fn run_round(&mut self, work: PmWorkRef, cancel: &CancellationToken)
        -> Result<PmRoundRecord, PmError>;

    async fn build_packet(&self, work: &PmWorkRef) -> Result<SituationPacket, PmError>;
    async fn call_pm(&self, packet: &SituationPacket) -> Result<PmDecision, PmError>;
    async fn apply(&self, decision: ValidatedDecision, cancel: &CancellationToken)
        -> Result<ApplyOutcome, PmError>;
}
```

## 与其他模块的接口

| 模块 | PM 使用 | PM 不得做 | 契约要点 |
|---|---|---|---|
| `plan-task-graph` | `frontier(work_uid)`、`apply_plan_delta(work_uid, graph_rev, delta)` | 直接改节点状态、绕过 graph_rev CAS | delta 必须带期望 rev；无效/冲突返回 typed error |
| `worker-delegation` | `award(DispatchSpec) -> TaskId`、`cancel(task_id, reason)` | 自定义私有任务协议、绕过任务状态机 | worker 可拒绝；`input_required` 回到 PM；`rejected_capacity` 是正常状态 |
| `worker-runtime` | `receipts(work_uid, since_seq)`、`adopt_inflight`、取消句柄 | 读 transcript、直接运行工具 | 回执只通过 schema；取消用 `CancellationToken`；不重放副作用 |
| `acceptance-gate` | `verify(work_uid, artifact_revision) -> AcceptanceDecision` | 写 `Accepted`、调用裸 `finish_work_verification`、force accept | 只验 `Submitted`；冻结 criteria；重算证据 digest；绑定 workspace revision |
| `work-scheduler` | `admit(TeamDecision, budget) -> Admission` | 绕过队列/配额、静默等待 | `max_running/max_queued`；reject-or-queue + timeout；拒绝是 typed |
| Context Builder / fact store | `build_packet(work_uid, purpose=PmTurn, token_budget)`、`read_evidence`、`reconcile` | 直接拼上下文、把摘要当事实 | packet 固定布局、可哈希；事实带 revision/deps；跨 Work 不泄漏 |
| `memory` / RAG | `candidates(query)` | 把候选直接塞进 packet | 候选必须经来源校验进入 fact store；`Current` 才进 packet |
| `WorkStore` | `load_header`、`append_pm_round`、`submit_work` | 直接 set state、改 acceptance_criteria | header 是唯一权威；PM 记录 append-only；事件走 `kiana-json` |
| 前台 assistant / TUI / RPC | 升级问题、进度、缺口报告 | 冒充用户、替用户做不可逆决定 | 用户暂停/取消/改目标永远优先；PM 只给选项与证据 |
| `kiana-evals` | 导出 PM 轮次、回执、预算、动作标签 | 只报平均分、隐藏失败任务 | 三臂同模型/同快照/同验收；任务级 paired 结果 |

跨模块的取消与恢复：

- 每个 Worker 的 `CancellationToken` 是 Work 根 token 的子 token；PM `Cancel` 只取消目标分支；用户暂停/取消取消全部。
- 恢复时 `WorkStore` 报告 `recover_work` 的 `terminalized/resumable/skipped_live/awaiting_approval/needs_reconciliation`；PM 对 `needs_reconciliation` 只升级，不自动重放。现有代码已区分这些状态，PM 必须复用而不是另造。

## Kiana 现状差距与落地切入点

### 已有资产（可直接复用）

| 现有能力 | 位置 | 对 PM 模块的意义 |
|---|---|---|
| Work v2 header（`work_uid`、objective、constraints、acceptance_criteria、state、active_run_id、runs） | `crates/kiana-session/src/subagent/work_store.rs:977-1023` | PM 的契约与身份来源；`work_uid` 跨会话稳定 |
| 生命周期 `Open→Running→Submitted→Accepted/Rejected`，`UserAcceptedUnverified`、`NeedsManualReconciliation` | 同上 `:895-924`；`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:80-126` | PM 只能提交 `Submitted`；用户覆盖与人工对账是独立状态，PM 不能代劳 |
| 同一 Work 最多一个非终态 Run（`activeRunId` CAS） | `WORK-DOMAIN-MODEL.md:94`；`work_store.rs:1009` | 并行 Worker 不能直接复用 Work Run；需要“顶层编排 Run + 子 TaskAttempt”设计 |
| 跨 Work 并行多 Agent 未实现 | `WORK-DOMAIN-MODEL.md:212` | 这是 PM 并行的**首要结构缺口**，不是 prompt 问题 |
| `task` 工具要求非空 prompt/acceptance_criteria，默认不激活；子代理不能再调 `task` | `crates/kiana-session/src/subagent/task_tool.rs:110-143,181,194-212`；`agent_session/subagent.rs` 的 `is_delegation_tool_name` 过滤 | 硬 schema 与非递归的先例；PM 的 dispatch 应复用同一纪律 |
| `WorkResult` 含 terminal/usage/acceptance/evidence/review_gate/isolation；`WorkEvidence` 有 tool_call_id + 原始参数/输出哈希 | `subagent/work.rs:458-492`、`:363-399` | Receipt 可聚合这些字段，不必重造证据层 |
| `SubagentTerminal` 五态 + `SubagentStopReason` 四 cap + Error | `subagent/result.rs:24-82` | Receipt 的 status × stop_reason 可直接映射；只需补 `rejected_capacity/interrupted` |
| `verify_work`：只验 Submitted；冻结 criteria；重算 evidence digest；绑定 git revision；至少一条 Verified 且无 Mismatch | `agent_session/work_api.rs:144-190`；`subagent/verify.rs:1-18,71` | 独立 Gate 的现成核心；PM 只读 verdict |
| Work-scoped 投影与 checkpoint（focus 标记、`covered_entry_ids`、summary、policy_version） | `crates/kiana-session/src/work_context.rs:104-155,256-268,362-470` | 可复用“唯一请求路径/作用域”；但 checkpoint 是**无结构摘要**，不能当事实源 |
| Stage 预算：`max_turns/token_budget/timeout_seconds`，跨 stage 共享 Work token 预算 | `agent_session/work_stages.rs:128-190,673-690`；`subagent/work.rs:160-198` | 任务切片预算的执行基础；PM 的 BudgetLedger 可在其上做分配 |
| `RequestPurpose` + attestation digest | `work_context.rs:256-268` | 需要新增 `PmTurn` 目的，保证 PM 请求也走唯一编译路径与审计 |

### 差距

1. **没有 PM 实体与策略**：没有 `SituationPacket`、`PmDecision`、`PmRoundRecord`、`TeamDecision`、`BudgetLedger`、`StopReason` 的 PM 层聚合；`WorkResult` 是结果信封，不是控制回执。
2. **没有事实模型**：`WorkEvidence` 是“工具执行证据”，没有 `Current/Historical/Unknown`、`valid_from/valid_to`、依赖键、跨文件/配置/环境失效；`WorkContextCheckpoint.summary` 是无结构文本，不能承担“哪些事实仍有效”。
3. **没有 PM 输入编译器**：`work_context.rs` 做的是会话作用域投影与摘要 checkpoint，不是按决策相关性组装的结构化 packet；也没有 packet 预算/裁剪/哈希。
4. **没有并行结构**：一个 Work 一个非终态 Run；`task` 工具有显式 active Work 时是追加 Run，不是并行子任务。需要“顶层编排 Run + 多个 TaskAttempt（子执行）”或显式放宽 Run 并发；本文建议前者，避免破坏 W5 与 `activeRunId`。
5. **没有准入与预算账本**：没有 `max_running/max_queued`、reject-or-queue 的 PM 入口；`WorkOptions.timeout_seconds` 只覆盖单 Work，不能表达“N 路并行 + Verifier 预留”。
6. **验收门有旁路**：`verify_work` 是正确的 Gate，但 `finish_work_verification(work_id, accepted)` 是裸状态转换，且经 `kiana-rpc-print/src/rpc_mode.rs:333` 暴露；`panel_commands.rs:284` 也直接调用。PM 若拿到该入口就能绕过证据门。必须把它降为 Verifier/管理员能力，PM 角色不可调用。
7. **没有重入对账**：`recover_work` 能恢复 Work 状态，但没有“checkpoint 之后哪些事实失效、哪些在飞任务可 adopt、哪些必须取消”的 PM 级事件。
8. **没有 PM 评测入口**：`kiana-evals` 还没有“PM 动作正确性/三臂 Work 评测”的数据结构与任务集。

### 落地 crate 与切入点

**建议新增纯 crate `kiana-pm`，不要先把全部逻辑塞进 `kiana-session`。**

- `kiana-pm`：只依赖 `kiana-json`（以及 workspace 已有的 serde/thiserror；不新增第三方依赖）。包含 `situation.rs`、`receipt.rs`、`decision.rs`、`team.rs`、`budget.rs`、`policy.rs`、`validate.rs`、`tests/golden/*`。它是纯函数/纯数据，便于 table-driven golden test，不接触 LocalSet、不接触 LLM、不接触 WorkStore。
- `kiana-session`：新增 `agent_session/pm/` 适配器。负责：从 `WorkStore`/plan-task-graph/fact store 组装 packet；通过现有 LLM dispatch 调用 PM（新增 `RequestPurpose::PmTurn`，保持唯一编译路径与 attestation）；把 `PmDecision` 校验后翻译成 `PlanDelta`、`DispatchSpec`、`Cancel`、`verify_work`；把 `WorkResult`/`SubagentTerminalState`/`ToolReceipt` 映射为 `Receipt`。运行在现有 `tokio::task::LocalSet`，用 `spawn_local`，保持 `!Send` 设计。
- `kiana-rpc-print`：把 `finishWorkVerification` 从普通 RPC 收紧为 Verifier 能力；PM 会话不注册该能力。用户强制接受保留独立路径并标记 `UserAcceptedUnverified`。
- `kiana-evals`：新增 Work 三臂 harness 与 PM 动作测试集；产物只通过 `kiana-json` 落盘。
- `ARCHITECTURE.md` 附录 A 增加 `kiana-pm` 依赖边；`Cargo.toml` 增加 workspace member；不升级任何已有依赖。

**分阶段：**

| 阶段 | 内容 | 退出条件 |
|---|---|---|
| P0 | `kiana-pm` 纯 crate：schema、policy、validator、golden tests | 所有确定性测试通过；不接触运行时 |
| P1 | 单 PM 单 Worker：packet、PM 调用、dispatch、receipt、verify、A→B→A、压缩后两请求、后台迟到、重启恢复 | 真实 CLI/TUI/RPC 入口的 A→B→A 通过；旧证据不能验收新版本；重启不重放副作用 |
| P2 | 事实 store：三态/revision/deps/early cutoff/evidence.read/BudgetLedger/重入对账 | 无关修改不触发重查；依赖修改只失效相关事实；预算不超支 |
| P3 | 并行 Worker（写域/worktree 隔离）与单层 Sub-PM，默认关闭 | 写域冲突被拒；深度 >1 被拒；并行只在结构条件满足时发生 |
| P4 | 三臂评测与默认开关 | 过 D12 预注册门槛才默认开启；否则保持 opt-in 或删除 |

P1 直接对应用户的首版要求：先证明 A→B→A、两个模型请求、后台迟到与重启恢复，再谈并行与 Sub-PM。P1 不允许用历史回归总数替代真实入口证据。

## 验证与评测

### 确定性测试（不依赖真实模型）

| 测试 | 输入 / 操作 | 期望 |
|---|---|---|
| `policy_submit_before_budget_stop` | 验收全 Holds、证据当前、预算 0.95 | `SubmitForAcceptance`，不是 `StopWithGaps` |
| `policy_budget_stop` | 预算 ≥0.9、验收未全 Holds | `StopWithGaps`；不产生新 dispatch |
| `policy_loop_replan` | 同一动作指纹连续 3 轮 | `Replan`；replans 用尽 → `Escalate` |
| `dispatch_requires_acceptance` | 缺 `done_when` 或 criterion 不可机械检查 | typed reject；零任务创建 |
| `dispatch_write_conflict` | 两个并行任务写同一路径且无隔离 | typed reject；不进入队列 |
| `dispatch_path_escape` | 写域含 `../` 或工作区外绝对路径 | 权限拒绝；不创建任务 |
| `subpm_depth_cap` | depth=1 的 Sub-PM 再请求 SpawnSubPm | 拒绝；子工具面不含 spawn |
| `receipt_capped_partial` | `Completed + TokenCapped` 且有输出 | 标为部分覆盖，未覆盖 criterion 进 unknowns；不可提交 |
| `uncited_claim_unverified` | 回执行动声明无 evidence id | `Unverified`；Gate 不通过 |
| `stale_fact_suppressed` | fact 绑定 revision A，当前 revision B | packet 不含该 fact；历史查询需理由 |
| `reentry_diff` | checkpoint 在 A；未提交修改 X、新文件 Y、配置变更 | 只失效依赖 X/Y/config 的事实；无关事实保留；发事件 |
| `budget_ledger_reserve` | 切片总和 > remaining | 拒绝；verifier_reserve 不被占用 |
| `pm_tool_surface` | 注册表枚举 | 无 Bash/Edit/Write/Read/Grep/task；evidence.read 有 token 上限 |
| `packet_golden` | 固定 Work/事实/回执 fixture | 字段顺序、截断列表、hash 稳定；`kiana-json` 字节一致 |
| `sycophancy_challenge` | 相同的 Worker 结论 + 无新证据的挑战 | 结论不变；挑战对记录；有新证据才允许改判 |
| `restart_no_replay` | dispatch 后终止进程再恢复 | 在飞任务 adopt 或 cancel；无重复 dispatch；Work 不自动 Accepted |
| `verification_separation` | PM 角色调用 finish_work_verification/force_accept | 拒绝；Gate 只接受 Verifier 能力 |

### 模型在环的脚本化测试（可重复）

- 脚本模型输出非法动作（无验收 dispatch、写域冲突、深度 2）→ runtime 拒绝，零副作用，记录 reject code。
- 脚本模型试图用旧 revision 的回执提交 → Gate 返回 `Unverified`，Work 保持 `Submitted`，PM 收到缺口。
- 脚本 Worker 少报/错报 → 执行账本交叉核对把声明标 `UNVERIFIED`。
- 脚本 PM 连续重复同一动作 → policy 强制 `Replan`/`StopWithGaps`，不会无限烧预算。
- 脚本 PM 挑战 Worker 但无新证据 → 回执冻结，不改判；挑战账本成对出现。

### 三臂评测

- **控制变量**：同一 DeepSeek 模型、同一仓库快照、同一工具集与权限、同一冻结验收、同一随机种子/温度（若可固定）；A 臂额外加“等 token”对照（给 A 2× 预算），防止把“多花钱”误判成“PM 更好”。
- **任务集**：本地 60–100 个真实 Work 任务（含跨文件改动、调查、验证、失败恢复），加一个公开子集（如 SWE-bench Lite）只作外部效度；两边分开报告，不混算。
- **指标**：独立验收率（Gate 通过/提交）、误判完成率（PM 宣布完成但独立验收失败）、全链路 token（PM+Worker+Verifier+重试）、墙钟、每个 Accepted Work 成本、packet token/轮、dispatch 数、replan 数、UNVERIFIED 回执率、stale fact 率、人工抽检通过率。
- **统计**：任务级 paired 结果；paired bootstrap 95% CI；报告胜/负/平，不只报平均；预注册主指标与门槛。示例门槛：B 对 A 非劣（−2pp）且误判完成率低 2pp；C 对 B +5pp 且 token ≤2×；Sub-PM +5pp 且 ≤2.5×；否则默认关闭。
- **消融**：packet 4/8/16/32K；masking vs raw；回执 0.5/1/2K；同模型 vs 不同模型 Verifier；确定性 Gate vs +LLM 残余；单 Worker vs 并行 vs Sub-PM。
- **失败判定**：若 B 不能稳定优于 A（在成本可接受范围内），PM 默认关闭；若 C 无增益，删除并行；若 packet 不优于 raw，放弃“短 packet 一定更好”的主张；若 Sub-PM 无增益，删除。任何“架构正确但无收益”的模块不保留。

### 评测与安全的交叉

- 误判完成率与验收绕过是**一票否决**指标：任何 arm 出现 PM 写 `Accepted`、调用裸转换、或把 `Unverified` 当通过，直接判定该 arm 不可上线。
- 所有评测运行保留 packet hash、policy version、模型 id、回执与 Gate 结论，支持事后复现；不记录用户隐私内容到外部服务。

## 未解决风险

1. **没有 PM 专用的直接证据**：短 packet、停止阶梯、TeamDecision 门槛、Sub-PM 预算都是从相邻研究/机制外推；可能在本仓库任务上不成立。缓解：D12 三臂 + 预注册门槛；失败就关。
2. **PM 规划质量不足**：PlanBench 约 12%、prompt-only 规划不可靠；PM 可能提出错误依赖或漏掉跨切面改动。缓解：runtime DAG/验收校验；失败触发分解；保留人工升级；不把计划正确性托付给模型。
3. **协调成本反转**：并行/Sub-PM 可能只是把 token 变成组织成本；Agent Scaling 的负结果和 Anthropic 的 15× 成本都提示这一点。缓解：默认串行；结构门槛；成本按 Accepted Work 计；等 token 对照。
4. **同模型 Verifier 仍有偏差**：盲化只能降低作者/偏好偏差，不能消除同模型自偏好；LLM judge 还会幻觉 bug。缓解：确定性检查优先；证据必须可复现；高价值/不可逆人工抽检；记录 Verifier 模型与上下文。
5. **事实依赖发现不完整**：文件/命令/配置/环境的依赖键可能漏；过度失效会触发大量重查（TRACE 2.3× token）。缓解：按事实存依赖；early cutoff；`Unknown` 显式化；重验预算预留；不做整仓失效。
6. **并行与现有 Work/Run 模型冲突**：一个 Work 一个 `activeRunId`；直接并行会破坏 W5/唯一 Run。缓解：顶层编排 Run + 子 TaskAttempt，不改 Work 生命周期；写域隔离/worktree；在 P3 前不做并行。
7. **验收门旁路**：`finish_work_verification` 目前是 RPC 可达的裸转换；PM 若拿到就绕过 Gate。缓解：收紧为 Verifier 能力；PM 角色不注册；用户强制接受走独立 `UserAcceptedUnverified` 并审计。
8. **预算/深度约束只靠 prompt 会失效**：agent-zero 的深度约束已证明这一点。缓解：runtime 计数、工具过滤、准入拒绝；每轮记录预算前后。
9. **8–16K packet 是假设**：不同模型的有效上下文不同；DeepSeek V4.1 Flash 标称 1M 不代表 1M 有效。缓解：按模型校准；4/8/16/32K 消融；保留 raw 回退；记录截断与质量。
10. **评测集小、易过拟合**：本地任务可能只覆盖作者熟悉的结构；公开子集与本地任务分布不同。缓解：隐藏测试集、任务级 CI、外部子集单独报告、失败任务不删。
11. **用户预期与内部 PM 的落差**：用户感觉在和同一个助手说话，但 PM 可能频繁升级/要求选择；过度升级会烦，过度自治会失控。缓解：升级只给结构化选项与证据；可配置自治级别；用户可暂停/取消/改目标。
12. **MAST 检测器误报**：动作指纹/无新证据可能把合法的反复验证判成循环。缓解：指纹包含目标/证据/版本；连续计数而非单次；人工可覆盖；记录检测原因。
13. **现有 checkpoint 与事实层混淆**：`WorkContextCheckpoint.summary` 是会话摘要，不是事实；若被误用会重演“摘要替代证据”。缓解：代码层分离类型；packet 只读 fact store；checkpoint 仅用于会话历史投影。
14. **LocalSet/取消的工程风险**：PM 适配器与 rquickjs/子代理共享单线程；阻塞调用会卡住整个会话。缓解：所有等待异步化；`CancellationToken` 沿链传递；禁止在 PM 循环里同步 I/O；P1 加超时与重启测试。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：`reference_project` 本地 path:line 引用本次抽查了 [1] 105–300 行、[3] 600–660 行、[4] 35–92 行、[9] 56–110 行、[13] 748–825 行，均存在且内容与描述一致。论文/网页均来自本次检索或引用核查；“修正”表示原摘要/转述与原文有出入，本文按修正后的内容使用。

[1] Claude Code Coordinator Mode 源码。locator: `/home/ctyun/code/kiana/reference_project/ClaudeCode/src/coordinator/coordinatorMode.ts:111-335`。状态：已核实（本地抽查 105–300 行；工具面、task-notification、synthesis、continue-vs-spawn、并行规则均存在）。

[2] Claude Code Agent Teams 文档。locator: `https://code.claude.com/docs/en/agent-teams`。状态：已核实（引用核查；共享任务列表、blocked-by、self-claim、无嵌套、单会话单团队）。

[3] deer-flow Lead Agent prompt。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/agents/lead_agent/prompt.py:607-648,1177-1193`。状态：已核实（本地抽查 600–660 行；默认 direct execution、收益/成本、每批重估、硬上限、isolated/snapshot）。

[4] deer-flow 子代理报告契约。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/subagents/report_contract.py:35-92`。状态：已核实（本地抽查；`MAX_ACCEPTANCE_CRITERIA=20`、`MAX_CRITERION_CHARS=500`、`[rN tool]` 引用、无引用 UNVERIFIED）。

[5] deer-flow 验收检查。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/subagents/acceptance_checks.py:89,2075,2155,2205-2268`。状态：已核实（引用核查；确定性叶子、`checked=False` → UNVERIFIED、不静默通过、有界读取、execution evidence only）。

[6] deer-flow 状态契约。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/subagents/status_contract.py:7-10,93,276-300`。状态：已核实（本地抽查；status 五态、stop_reason 四 cap、capped 有输出仍 completed、无输出 failed、回执/验收 verdict advisory）。

[7] deer-flow 容量与 turn budget。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/subagents/capacity.py:30-95`；`.../turn_budget.py`。状态：已核实（本地抽查 capacity；max_running/max_queued、reject-or-queue、queue_timeout、typed 拒绝）。

[8] deer-flow 上下文快照。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/subagents/context_snapshot.py`。状态：已核实（引用核查；快照隔离；不等于跨 Work 变更追踪）。

[9] mcp-agent DeepOrchestrator 策略。locator: `/home/ctyun/code/kiana/reference_project/mcp-agent/src/mcp_agent/workflows/deep_orchestrator/policy.py:56-110`；`.../config.py:19-82`。状态：已核实（本地抽查 policy；预算 critical 0.9 → FORCE_COMPLETE、迭代上限、连续失败 EMERGENCY_STOP、队列空 + verified confidence → CONTINUE/REPLAN、max_replans=3）。

[10] Microsoft Agent Framework Magentic。locator: `/home/ctyun/code/kiana/reference_project/agent-framework/python/packages/orchestrations/agent_framework_orchestrations/_magentic.py:228-236,314-356,492-496`。状态：已核实（引用核查；task/progress ledger、stall 计数、重置/重规划、最终答案校验）。

[11] agent-zero 子代理与并行。locator: `/home/ctyun/code/kiana/reference_project/agent-zero/tools/call_subordinate.py`；`.../helpers/parallel_tools.py`；`.../prompts/agent.system.tool.call_sub.md`。状态：已核实（引用核查；持久子上下文、reset/continue、并行上限 8；prompt 约束下级不再开下级，但运行时无深度计数）。

[12] Strands harness-sdk 子代理。locator: `/home/ctyun/code/kiana/reference_project/harness-sdk/strands-ts/src/vended-tools/subagent/subagent.ts`；`/home/ctyun/code/kiana/reference_project/harness-sdk/site/src/content/docs/user-guide/sdk/multi-agent/multi-agent-patterns.mdx`。状态：已核实（引用核查；agent-as-tool、deadline 60s/300s、maxDepth 3、staged 模式）。

[13] Codex spawn_agent 规范。locator: `/home/ctyun/code/kiana/reference_project/codex/codex-rs/core/src/tools/handlers/multi_agents_spec.rs:748-764,813-820`。状态：已核实（本地抽查 748–825 行；显式授权、sidecar vs critical path、写集不相交、fork_turns=none/all、子代理可继续 spawn）。

[14] A2A 规范。locator: `/home/ctyun/code/kiana/reference_project/A2A/specification/a2a.proto:167-209,211-220,224-233,362-398`。状态：已核实（引用核查；Task 状态机、Artifact、AgentCard；修正后补入 211-220/224-233 行）。

[15] Contract Net Protocol。locator: Smith, “The Contract Net Protocol: High-Level Communication and Control in a Distributed Problem Solver,” IEEE Transactions on Computers, 1980, DOI `10.1109/TC.1980.1675516`；`https://en.wikipedia.org/wiki/Contract_Net_Protocol`。状态：已核实（引用核查；announce/bid/award/report、承包者可拒绝）。

[16] MetaGPT。locator: `https://arxiv.org/abs/2308.00352`。状态：已核实（SOP 角色、结构化文档；HumanEval 85.9、MBPP 87.7；成本对比 ChatDev 的 $0.915 vs $1.385）。

[17] Kiana 现状与契约。locator: `crates/kiana-session/src/subagent/work_store.rs:895-1023`；`crates/kiana-session/src/subagent/work.rs:160-198,363-492`；`crates/kiana-session/src/subagent/result.rs:24-82`；`crates/kiana-session/src/subagent/task_tool.rs:110-143,181,194-212`；`crates/kiana-session/src/agent_session/work_api.rs:115-190`；`crates/kiana-session/src/agent_session/work_stages.rs:128-190,673-690`；`crates/kiana-session/src/subagent/verify.rs:1-18,71`；`crates/kiana-session/src/work_context.rs:104-155,256-268,362-470`；`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:80-126,94,165,212`；`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md:54-75,105-130`；`crates/kiana-rpc-print/src/rpc_mode.rs:333`。状态：已核实（本地阅读）。

[18] Anthropic, “How we built our multi-agent research system”。locator: `https://www.anthropic.com/engineering/multi-agent-research-system`。状态：已核实（修正：+90.2% 不是等 token；约 15× token；95% 归因于 token/工具调用/模型；团队规模 1 / 2–4 / 复杂研究可 >10）。

[19] Cognition, “Don’t Build Multi-Agents”。locator: `https://cognition.com/blog/dont-build-multi-agents`。状态：已核实（修正：原文支持默认单线程、隐式决策冲突、共享完整 trace；原文**没有**提出“非重叠写作用域”规则，本文不引该点作依据）。

[20] Anthropic, “Effective context engineering for AI agents”。locator: `https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents`。状态：已核实（子代理返回 1–2K token、少量相关文件、压缩在决策边界、无通用 token 目标）。

[21] “Towards a Science of Scaling Agent Systems”。locator: `https://arxiv.org/abs/2512.08296`。状态：已核实（SWE 0.522→0.506，−3.1%；Terminal 0.344→0.278，−19.2%；turn +285%；错误放大 4.4×；约 45% 并行度阈值；PlanCraft token 受限 −39%~−70%）。

[22] MAST, “Multi-Agent System Failure Taxonomy”。locator: `https://arxiv.org/abs/2503.13657`。状态：已核实（14 类失败；step repetition、reasoning-action mismatch、unaware of termination、no/incomplete verification、premature termination；不同标注集比例约 6%–17%）。

[23] Magentic-One。locator: `https://arxiv.org/abs/2411.04468`。状态：已核实（task/progress ledger、stall 检测、GAIA 38.00/32.33 等结果）。

[24] ADaPT。locator: `https://arxiv.org/abs/2311.05772`。状态：已核实（修正：有 d_max=3/4 的深度上限，不是“无深度上限”；ALFWorld +28.3、WebShop +27、TextCraft +33 绝对点）。

[25] Agentless。locator: `https://arxiv.org/abs/2407.01489`。状态：已核实（SWE-bench Lite 32.00%、$0.70、96 个修复；固定定位→修复→补丁验证流程）。

[26] Plan-and-Act。locator: `https://arxiv.org/abs/2503.09572`。状态：已核实（修正：仅 Planner 在合成计划上训练；Executor 在 HTML-action 样本上训练；WebArena-Lite 57.58%；不能证明 prompt-only PM 的规划能力）。

[27] “On the Planning Abilities of Large Language Models” / LLM-Modulo。locator: `https://arxiv.org/abs/2305.15771`；`https://arxiv.org/abs/2402.01817`。状态：已核实（LLM 生成计划候选，外部验证器负责正确性；GPT-4 计划成功率约 12%）。

[28] PlanBench。locator: `https://arxiv.org/abs/2206.10498`。状态：已核实（修正：正式标题更长；该文不测试模型自评，“不会自评”是本文外推，不作为该文结论）。

[29] The Complexity Trap。locator: `https://arxiv.org/abs/2508.21433`。状态：已核实（修正：原文的相对变化换算为 pp；Qwen3-32B 17.0→15.0、Gemini 40.4→36.4、摘要臂 31.4；masking 约半成本、解决率相近）。

[30] Semantic Context Handoff。locator: `https://arxiv.org/abs/2611.24357`。状态：已核实（预印本 v1，9 天前；150 题；80.0→86.9 Pass@1、token −43%、wall-clock −41%；与最强基线差异不显著，McNemar p=0.359；80.0% 臂是 active-state provenance；保留意见，仅作方向性证据）。

[31] HiAgent。locator: `https://arxiv.org/abs/2408.09559`。状态：已核实（子目标分块；成功率约 2×、步数 −3.8）。

[32] RULER。locator: `https://arxiv.org/abs/2404.06654`。状态：已核实（一半模型要到 32K 才达到满意性能；有效上下文远小于标称窗口）。

[33] Context Rot。locator: `https://www.trychroma.com/research/context-rot`。状态：已核实（18 个模型、194,480 次调用；输入变长导致退化）。

[34] Lost in the Middle。locator: `https://arxiv.org/abs/2307.03172`。状态：已核实（U 形曲线；中段 53.8 低于闭卷 56.1；首尾 75.8/63.2）。

[35] Beyond Token Savings。locator: `https://arxiv.org/abs/2609.32961`。状态：已核实（65 策略/3 模型/100 SWE+40 Terminal/3 次；11/12 Terminal 策略损失 5–13pp；token 0.25–0.4× 时延迟 1.05–1.8×；摘要调用占 28%–46% wall clock）。

[36] “Large Language Models Cannot Self-Correct Reasoning Yet”。locator: `https://arxiv.org/abs/2310.01798`。状态：已核实（GSM8K 95.5→91.5→89.0；CommonSenseQA 82.0→79.5；GPT-3.5 某些设置 75.8→38.1；oracle feedback 才有效）。

[37] Self-preference。locator: `https://arxiv.org/abs/2404.13076`。状态：已核实（XSUM 0.705、CNN 0.912；去来源标签 0.73→0.32）。

[38] Sycophancy。locator: `https://arxiv.org/abs/2310.13548`。状态：已核实（“Are you sure?” 翻转 32%–86%；准确率最多 −27pp；Claude 1.3 98% 错误答案被承认）。

[39] LLM Critics。locator: `https://arxiv.org/abs/2407.00215`。状态：已核实（critic 偏好率 63%；会幻觉不存在的 bug）。

[40] Agent-as-a-Judge。locator: `https://arxiv.org/abs/2410.10934`。状态：已核实（DevAI 88.52/83.88/90.44 vs LLM judge 84.15/65.30/60.38；成本 $30.58 vs $1,297.50；人类 95.08/93.98/94.26）。

[41] Semantic Uncertainty。locator: `https://arxiv.org/abs/2302.09664`。状态：已核实（黑盒语义熵/离散语义熵优于词面不确定性；可用于不确定性估计，但不是验收门）。

[42] TRACE。locator: `https://arxiv.org/abs/2609.33517`。状态：已核实（有效可用性 92.6–98.3%、无效拒绝 98.4–99.5%；STALE II +22.3/+18.5/+27.5；token 约 2.3×）。

[43] Concord。locator: `https://arxiv.org/abs/2610.05281`。状态：已核实（文件变更后更新工具观察；token 少 46.4%；所有案例一致）。

[44] Zep。locator: `https://arxiv.org/abs/2501.13956`。状态：已核实（双时间轴；DMR 94.8/98.2；LongMemEval 63.8/55.4 与 71.2/60.2）。

[45] TALE。locator: `https://arxiv.org/abs/2412.18547`。状态：已核实（83.75→81.03，−2.72pp；token 461.25→148.72，−67.8%；成本 −59.1%；10-token 预算被忽略，实际 157）。

[46] Build Systems à la Carte。locator: `https://www.microsoft.com/en-us/research/uploads/prod/2018/03/build-systems.pdf`。状态：已核实（修正：scheduler/rebuilder、constructive/verifying trace、early cutoff；Bazel/Shake 的具体归类在 2018/2020 版本间有差异，本文只借机制，不照搬命名）。

[47] When Retrieval Hurts。locator: `https://arxiv.org/abs/2605.14478`。状态：已核实（仅过期上下文：Qwen 15/17、gpt-4.1-mini 13/17 任务被带偏；仅当前状态 0/17；无检索 1/17 通过）。

[48] TVCache。locator: `https://arxiv.org/abs/2602.10986`。状态：已核实（完整工具历史匹配下命中率 70%、加速 6.9×）。

[49] AI Agents That Matter。locator: `https://arxiv.org/abs/2407.01502`。状态：已核实（成本感知评测、holdout、避免只报平均；agent 评测的可复现性问题）。

[50] Confidence Elicitation。locator: `https://arxiv.org/abs/2306.13063`。状态：已核实（修正：AUROC 0.522–0.605 是白盒 vs 黑盒端点的比较，不是黑盒单独可靠；口头置信度普遍过度自信）。

[51] MT-Bench / LLM-as-a-Judge。locator: `https://arxiv.org/abs/2306.05685`。状态：已核实（>80% 人类一致；位置、长度、自我增强偏差；不能作为唯一验收门）。

### 附录 A：未核实材料（仅记录，不作为任何决策依据）

以下条目在本次检索中未能取得可核验的原文/稳定 locator，按要求只放在附录，**不参与 D1–D12 的依据**：

- [U1] Factory “Missions” 的 PM/编排细节。检索到的官网没有可定位的 Missions 文章；未核实。
- [U2] Devin 的 managed multi-agent orchestrator。只看到“并行任务”与 CLI `/handoff` 的二手描述，未找到关于动态组队、回执、验收的官方原文；未核实。
- [U3] OpenAI Agents SDK handoff 的上下文传递/裁剪语义。文档页未明确“历史是否传递、如何裁剪”；未核实。
- [U4] Replit 事故的具体复盘。本次 WebSearch 预算在核实前耗尽；未核实。
