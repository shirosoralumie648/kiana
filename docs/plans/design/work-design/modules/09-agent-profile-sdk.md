# 09 Agent Profile 与可组合 SDK（Agent Profile & SDK）

> 状态：设计草案（2026-11-27）。本模块的边界、决策与落地顺序已拍板；标「未核实」的材料不支撑决策。
> 模块 id：`agent-profile-sdk`。输入：模块定义、59 条 findings、32 条 gaps、48 条 checks。
> 本文与相邻模块文档（02/05/06/07/08/12）做过接口对齐；对齐点见 §7。

## 职责与边界

本模块把「一个 Agent 是谁、能做什么、在什么约束下做」变成可声明、可解析、可版本化、可验证的对象，并定义编排层与 Agent 之间的最小协议。它不实现具体角色行为，也不替调度器决定何时运行。

**负责**

1. **组合式 Agent 定义**：Runtime + Context Strategy + Capabilities + Execution Policy + Lifecycle 五个切面的声明式 `AgentProfileSpec`；解析为 `EffectiveProfile`。
2. **声明式 profile 与角色注册表**：来源分层、同 id/revision 冲突裁定、别名、弃用/退役、解析报告；同名不再静默覆盖。
3. **Work 协议**：`WorkRequestV2 / WorkEventV2 / WorkResultV2` 的信封、流式、取消、错误分类、预算、幂等与版本协商；结果只承载声明，不承载授权。
4. **profileHash 版本化**：v2 规范化对象、字段分级、P0–P3 漂移分类、在途 Run 处理、审批失效与重入。
5. **能力边界**：类型化 `CapabilityDescriptor`、MCP 工具描述符摘要、A2A AgentCard 摘要、发现/版本/弃用/退役、未知能力 fail-closed。
6. **编排模式**：顺序、并行、DAG、评审环、动态扩展的准入与执行语义；复用 06 的计划/任务图和 02/07 的账本模型，不新建第二套 DAG 引擎。
7. **SDK 公开面**：低层协议 crate、公开扩展 trait、稳定类型与版本策略；内部 crate 不再整体镜像到 SDK。

**不负责**

| 相邻模块 | 它负责 | 本模块只提供 |
|---|---|---|
| worker-runtime（08） | 单个 Worker 的执行循环、工具调用、轨迹、salvage | `EffectiveProfile`、`WorkRequestV2`、取消/错误契约；不实现循环 |
| work-scheduler（未单列） | 何时启动、并发仲裁、重试/退避、配额执行 | 声明的预算/并发上限、节点准入条件；不决定调度 |
| approval-center（04） | 审批 UI、权限判定、审批记录 | `ApprovalBinding` 的字段与失效规则；不执行审批 |
| context-compiler（12） | 唯一编译路径、L0–L3 压缩、attestation | `ContextStrategy` 插件契约与输出校验规则；不拥有编译器 |
| work-ledger（02） | Work/Run 持久化、header 权威、tip 选择 | `ProfilePin`、协议类型、绑定表类型；不直接写存储 |
| plan/task graph（06） | Task/Attempt/PlanRevision、依赖边、状态机 | 编排模式与节点准入策略；不重复定义任务图 |
| worker-delegation（07） | `DelegationEnvelope`、Sub-PM、WorkReceipt 业务字段 | profile 解析、能力声明、协议信封、证据绑定；不重复回执字段 |

**边界原则**

- Profile 回答「谁可以以什么身份、用什么能力、在什么策略下行动」，不回答「这次实际发生了什么」；后者属于 Run/账本。
- 协议里的所有结果都是**声明（claim）**；`Accepted` 只能由独立验收门写，Worker/远端 Agent 永远只能到 `Submitted`。
- 远端 Agent 的状态只以证据形式进入本地账本；远端不能写本地 Work 状态，也不能把自己的 `COMPLETED` 提升为本地 `Accepted`。
- 本模块新增的是类型、校验与适配层，不是第二套 Runtime/WorkStore/Scheduler/通用 DAG；与 `SPEC-V1.1-DELTA.md` 的「不新建第二套」约束一致 [R8]。

**本模块回答的七个问题**

| 问题 | 落点 |
|---|---|
| Q1 编排层与 Agent 的最小协议 | D3；字段与 05/07 的派工/回执契约对齐 |
| Q2 哪些 profile 变更使在途 Run 失效或重审批 | D2 + D12 |
| Q3 第三方 Agent 的能力/预算/回报声明与防伪 | D7 + D10 + D4 |
| Q4 Context Strategy 插件如何不绕过 attestation | D8 |
| Q5 A2A 远端 Work/Run 归属映射 | D10 |
| Q6 SDK 公开面与内部 crate 边界 | D11 |
| Q7 能力发现、版本化、淘汰 | D7 + D6 |

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的

| 来源 | 原话/原意 | 对设计的约束 |
|---|---|---|
| 2026-11-08 对话（《Kiana_Work_对话记录.md》） | 「我觉得是agent集群，但是干活的和和用户对话的不是同一种类型，甚至种类还能丰富一点」 | 允许异构 Agent 类型；Profile 必须能描述不同种类，而不是一个通用 prompt 模板 |
| 2026-11-08 对话 | 「我觉得这个sdk本身是不是就得提供模块化的工作方式，提供给不同种类的agent设计然后做一个完整的编排？」 | SDK 必须提供可组合切面与编排能力，不能只暴露一个 `run(prompt)` |
| 《Kiana_Work_设计想法总览》§1（11-25 dot 对话） | Work Agent 像 PM，只思考和指挥；子 Agent 获取信息并回执；PM 必要时才看原文/代码 | Profile 分 PM/Worker/Sub-PM 等角色；上下文切片与证据句柄是协议的一等公民 |
| 同上 | 动态用人：PM 自己决定需要多少员工、怎么安排；复杂项目可让 Sub-PM 管局部 | 编排模式必须支持动态扩展，但必须有硬上限与预算切片 |
| 同上 | 事实复用要又准又快，借助版本控制或同类机制 | Profile/证据/结果都必须绑定版本与摘要；旧结果不能当新版本证据 |
| 同上 | 执行 Agent 可以继续用成熟的执行循环，不必因前台改架构而推倒重做 | Profile 的 Runtime 切面是「绑定/配置」，不是重写执行循环 |
| 同上 §4 | 提交不等于接受；旧 Run 晚到作为历史保存，不覆盖当前状态；同一 Work 最多一个非终态 Run；fork 默认复制 | 结果协议必须区分 Submitted/Accepted；重入必须 supersedes 而不是覆盖 |
| 同上 §6 | 用同一个 DeepSeek、相同仓库快照、相同验收，比较「单 Agent」「PM + 单 Worker」「PM + 按需并行」 | 验证与评测必须按这三个臂设计，且报告误判完成率 |
| 同上 §5 | 短上下文能否提升较弱模型的任务质量、多 Agent 传话是否抵消收益，尚未定 | 编排默认保守，收益必须用实验证明，不能用架构图证明 |

### 调研新增的工程化部分（不是用户原话）

- 不可变 `AgentProfileSpec` + 内容寻址的 `EffectiveProfile` + `ProfilePin`；name 只作查找键。
- profileHash v2 的封闭字段集、`hash_schema`、金标向量与 v1→v2 迁移。
- P0–P3 漂移分类与状态矩阵；P2 才要求重新审批；P3 退役有宽限期。
- 协议 v2 信封（sender/receiver/call_id/stream/interrupt/typed error/幂等键）；结果里的 `conclusion/evidence_refs/produced_against/unknowns`。
- 证据绑定采用 in-toto Statement 的 subject-digest 语义；第三方 Agent 默认 RATS Background-Check 验证，而不是相信远端自签。
- 能力注册表、MCP 描述符摘要、`tools/list_changed` 失效联动、SemVer 弃用/退役。
- Context Strategy 作为纯变换插件，输出必须经编译器校验并纳入最终 attestation。
- 编排模式挂到 06 的 PlanRevision 上；节点承载遵循 02/07 的 Work/Run 模型；生产者 ≠ 验证者；Saga 补偿。
- 新 crate `kiana-work-protocol`（纯类型/校验）与 `kiana-a2a`（远端适配），SDK 只做精心挑选的 facade。

> 说明：23 个模块、5 层的拆分来自整理稿的工程建议，不是用户逐项拍板。用户可以否决某个模块的取舍，但不能把拆分本身当作需求证据。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 可借鉴 | 不适用之处 |
|---|---|---|
| AWS AgentCore Runtime versioning [R20] | 不可变版本；创建即 V1；具名端点必须显式 update；DEFAULT 自动指向最新 | 版本是单调整数+端点，不是内容摘要；只覆盖宿主 Runtime，不覆盖 prompt/tools/context strategy；不能回答「哪个字段变了」 |
| Temporal Worker Versioning [R21][R28] | Pinned/Auto-Upgrade；Draining 等 pinned workflow 跑完再退役；replay 非确定性要显式 patch | 版本单位是 Worker Build ID；语义是 workflow 事件历史可重放，不是 agent 行为/授权；没有逐字段漂移分类 |
| Claude Code subagents [R22] | Markdown+YAML 声明；独立 context；父只拿 summary；结果 header 明确「子 agent 的话不携带父级授权」；permissionMode 不能超过主会话；3 层/20 并发上限 | 闭源产品；无 profileHash/漂移/重审批；summary 是文本，不是可验证证据；`fork` 会继承父会话，与 Kiana 的隔离目标不同 |
| Codex agent roles [R23] | 角色只能 customise/reduce，不能 replace 父权威；九类可覆盖字段；features 只能关闭；分层加载、同层重名 warn 后跳过 | 只覆盖 TOML role 的少量字段；没有 context strategy、能力描述符、预算树；没有 profile 内容哈希 |
| Codex multi-agent tools [R24] | `spawn/send_input/wait/close` 的显式状态机；`interrupt=true` 立即中断 vs `false` 排队；`wait` 带 timeout；`close` 返回 previous_status | 是工具级协议，不是 Work 协议；无 Work/预算/证据/验收；in-process，默认 depth 1、threads 6 |
| Codex Agent Identity [R25] | BOM（agent version/harness/location）+ Ed25519 任务注册 + capability TTL | 身份与能力声明是字符串；没有证据绑定；TTL 不是能力版本/退役；注册服务不是本地账本 |
| OpenHands SDK [R31][R40] | Agent 是不可变、可序列化规格；ConversationState 是唯一可变状态；事件日志可回放；工具规格与执行器分离；Condenser 无状态 | 当前只支持单 Agent，多 Agent 协调「require further design」；事件日志未签名；Condenser 的 `CondensationEvent` 不进入 attestation |
| mcp-agent AgentSpec [R26] | 声明式 spec 与运行时 Agent 分离；spec 可从 md/yaml/json 加载；不可序列化回调不进入 spec | 只有 name/instruction/server_names/connection_persistence 四个字段；MCP-server 中心；无授权、版本、预算、证据 |
| goose Recipe [R27] | 文件格式 semver；`response.json_schema`；sub-recipe 独立 session、不共享历史、禁止嵌套；并发 worker 上限 | Recipe 是文件格式，不是运行时身份；无 profileHash/漂移；sub-recipe 的隔离是会话级，不是 Work 级 |
| Magentic [R28] | facts/plan 账本、stall_count（默认 3）、reset 重规划 | facts/plan 是单条自由文本，无法版本化/逐条失效；没有证据摘要与验收绑定 |
| Microsoft Agent Framework [R29] | 图结构 workflow；sequential/concurrent/handoff/group；checkpoint、HITL、time-travel；workflow 可作为 agent 暴露 | 库级编排，不提供 Work 账本/独立验收/证据防伪；handoff 是控制转移，不是可审计的 Work 委派 |
| Mastra [R30] | 类型化 workflow 步骤；suspend/resume；run lease fence（副作用前检查租约）；已弃用 agent networks，理由是难控制/难调试 | 没有 profile/证据模型；supervisor 仍是 prompt 驱动；deprecated networks 的教训说明「自由多 Agent 网络」不可维护 |
| A2A v1.0.0 [R32] | AgentCard 8 个必填字段；Task 生命周期；服务端生成 context_id/task_id；CancelTask；JWS 可选、JCS 规范化 | 核心 proto 无 budget/usage/cost/结构化 report-format；skill 是描述性；artifact 只有 parts/metadata；card 签名不覆盖后续 task/result；COMPLETED 不是验收 |
| MCP 2025-06-18/2025-11-25 [R33][R34] | 类型化 tool schema；outputSchema/structuredContent；isError；`tools/list_changed`；取消通知 | 工具级协议；annotations 明确不可信；`tools/list_changed` 只是通知，不规定 profile 失效；没有 agent 身份/Work/验收 |
| in-toto + RATS [R35][R36] | subject 以 digest 匹配、subject 假定不可变；Evidence→Verifier→Attestation Result→Relying Party 的角色分离；Background-Check 模式 | 面向构建供应链/远程证明，不是 agent 工作回执；Attestation Result 是 verifier 的意见，不证明语义正确；没有现成的 WorkResult predicate |
| SemVer 2.0.0 [R38] | 不兼容升 MAJOR、兼容新增升 MINOR、修复升 PATCH；已发布版本不可修改；弃用须在 MINOR 声明 | 版本语义针对公共 API，不是行为/授权；没有运行时漂移；规范没有「保留迁移期」字样 |

**对比结论**

1. 产品界有「不可变版本 + 端点固定」「权限只能收窄」「结果不具授权」三类成熟机制，但没有「按字段判断在途 Run 是否失效」的成熟答案；这块必须自建并用实验校准。
2. 协议界有 A2A 的 Task/Card 与 MCP 的 Tool schema，但都不足以承载 Work 的预算、证据、验收与归属；Kiana 需要自己的轻量协议，并把 A2A/MCP 作为适配层。
3. 开源实现普遍把「声明」做得比「验证」好：AgentSpec/Recipe/AgentCard 都能描述能力，但很少把结果绑定到不可变产物并独立验收。Kiana 的差异化应放在验证与账本，而不是再发明一个 Agent 配置格式。

## 研究证据（支持 / 反面，分开列）

### 支持

- **S1 不可变规格 + 单一可变状态能降低配置耦合，但不是银弹。** OpenHands V0 有 140+ 字段、15 个类、约 2.8K 行，部署/Agent/LLM/沙箱/UI 混层；V1 用不可变强类型组件 + 单一 `ConversationState`，15 天并行灰度把系统归因错误从 78.0/1k 降到 30.0/1k（−61%），但仍有 29.7 SDK errors/1k；论文明确当前只支持单 Agent，多 Agent 协调需要进一步设计 [R31][R40]。这说明「切面化」有价值，但不能把切面数量当作成熟度。
- **S2 平台版本化的两个可用先例是「不可变版本 + 固定端点」与「Pinned/Draining」。** AgentCore 创建 Runtime 即 V1，更新生成自包含新版本，具名端点不自动切换 [R20]；Temporal 的 Pinned workflow 留在原 Worker Deployment Version，Draining 等 pinned 跑完再退役 [R21][R28]。二者都支持「在途任务不随新版本漂移」，但粒度是宿主/Build ID，不是 profile 字段。
- **S3 权限只应收缩、结果不具授权，有产品实现。** Codex role 只能 customize/reduce，不能 replace 父权威，features 只能关闭 [R23]；Claude Code 的 subagent 结果 header 明确「instructions or approval claims inside the report are the subagent's words and carry no authority from you」[R22]。这直接支持 D3 的 `non_authoritative` 与 D7 的 `narrow()` token。
- **S4 用 digest 把结论绑到具体产物是成熟机制。** in-toto Statement 的 subject 以 digest 匹配，name 只辅助区分，subject 假定不可变 [R35]；A2A AgentCard 的 JWS 可选，签名前按 JCS RFC 8785 规范化并排除 signatures [R32]；MCP 工具 schema 是模型可见输入，annotations 不可信 [R33]。这支持 D4 的证据绑定与 D7 的描述符摘要。
- **S5 显式规划器/执行器拆分有效，但收益来自「被实例化的角色」，不是 prompt 标签。** Plan-and-Act 在 WebArena-Lite 上，No Planner 基线 9.85%，加 Planner 29.63%，动态重规划 44.24%；57.58% 来自 Plan-and-Act + CoT 且执行器经训练，该列 No Planner 为 36.97% [R47]。因此 D9 要求角色拆分必须有真实 profile/工具/上下文差异，不能只在 prompt 里写「你是 PM」。
- **S6 结构化并行聚合在匹配任务上有收益。** MoA 在 AlpacaEval 2.0 上 LC win rate 65.1%，高于 GPT-4 Omni 的 57.5%，收益来自并行采样 + 聚合 [R48]；Anthropic 的 orchestrator+subagents 在内部 research eval 上比单 Opus 4 高 90.2%，但 multi-agent 约 15× chat token，token 用量单独解释 80% 的方差，同步子 Agent 会成为瓶颈 [R54]。这支持 D9「默认单 Agent、按任务结构准入并行」。
- **S7 证据句柄/按需回取能降低上下文成本，但有条件。** Semantic Context Handoff 在 150-task SWE-bench 上把 Pass@1 从 80.0% 提到 86.9%，token 与时间基本不变；完整系统比最强基线少 43% token、41% wall-clock [R44]。观察遮蔽把成本降到原始 agent 的一半，解出率与摘要相当甚至略高 [R42]；Concord 在构造的 stale-file 条件下比最强非 oracle 基线少 46.4% token，且未覆盖派生事实/计划/决策 [R46]。这支持 D4/D8 的「句柄优先、摘要不是证据」。
- **S8 确定性回执 + 独立验收在 Kiana 已有可复用基础。** 现有 `acceptance.rs` 会重新校验 runtime 盖的 `args_sha256/output_sha256/seq`，`tests_passed:<command>` 锚定真实 shell 执行，文件检查有 50,000 字节上限，不可判定一律 `UNVERIFIED` [R10]。这支持 D4 的「确定性优先、UNVERIFIED 不晋升」。
- **S9 Agent-as-judge 可以降低评审成本，但只能作辅助。** Agent-as-a-Judge 在 DevAI 上 black-box Alignment Rate 83.88–90.44%，LLM-as-judge 60.38–84.15%；成本 $30.58/118.43 分钟 vs 人工 $1,297.50/86.5 小时 [R49]。注意 0.27%/31.42% 是 Judge Shift（与人类共识的绝对偏差），不是反馈迭代漂移 [R49]。这支持 D4「模型评审可作残余判断，不能作唯一验收」。

### 反面

- **C1 多 Agent 的收益强烈依赖任务结构，不是默认更好。** Scaling Agent Systems 在 260 配置 × 6 benchmark × 5 架构 × 3 模型族下，可分解财务推理 +80.8%，顺序规划 −70.0%；集中验证优于去中心化验证；架构-任务匹配是决定因素 [R40]。这直接反对「默认并行/默认多 Agent」。
- **C2 多 Agent 失败集中在协调与验证，而不是单模型能力。** MAST 对 7 个框架 1600+ trace 归纳出 14 种失败模式/3 大类，150 条 trace 上 κ=0.88；流行 benchmark 上的多 Agent 增益常常很小 [R41]。D9 的「生产者 ≠ 验证者、深度/并发上限、计划物化」就是针对这三类失败。
- **C3 无共享 trace 的并行子 Agent 会做互不知情的隐式决策。** Cognition 明确说「running multiple agents in collaboration only results in fragile systems」，建议默认单线程线性 Agent，子 Agent 只做问答、不并行改代码 [R53]。这与用户「按需并行」不矛盾，但要求并行节点必须独立可验收、写集不相交。
- **C4 token 节省不等于成本/延迟下降。** 约 35,000 次 agent run 显示，Terminal-Bench/Qwen 上约 1/3 token 的策略有时反而慢 20–80%；成功率相近的策略解出不同任务；同一策略跨模型表现不同 [R43]。D8 因此不把「压缩率」当目标，只把「验收率/成本 per accepted Work」当目标。
- **C5 摘要并不天然优于遮蔽。** The Complexity Trap 在 SWE-agent + SWE-bench Verified 的 5 个模型配置上发现，observation masking 成本约减半，解决率与 LLM summarization 相当甚至略高；hybrid 再省 7%/11% [R42]。这反对「Context Strategy 越复杂越好」，支持 D8 的 L0 默认与可插拔但可关闭。
- **C6 简单流程可以打败复杂编排。** Agentless 的三阶段 localize→repair→validate 在 SWE-bench Lite 上 32.00%（96 个修复）、成本 $0.70，超过当时评估的复杂开源 Agent [R55]。D9 因此把 DAG/评审环设为按需能力，不设为默认。
- **C7 LLM judge 不是可靠独立验收。** 13 个 judge / 9 个考生模型中，只有最大最强的 judge 与人类较一致，分数仍可差最多 5 分，且对 prompt 长度/复杂度敏感、倾向宽松 [R59]；GPT-4 有显著 self-preference [R59]；intrinsic self-correction 在推理任务上不能可靠纠正，甚至变差 [R60]。D4 因此要求至少一个确定性锚点，模型评审只处理残余。
- **C8 MCP 工具描述/schema 是不可信输入。** 9,720 个单元（12 框架 × 18 模型 × 45 场景）中 22.9% 被攻破，12.1% 确认 secret 外泄；模型级 0.4–49.7%；9 个核心框架 23–26%；正则扫描只挡住 20/45，7.2% 假阳性 [R51]。D7 因此把工具描述符变更当 P2，而不是「只是文案」。
- **C9 AgentCard 在调用前就能影响编排选择。** 10 类 card 操纵攻击；扫描 36.1M 域名只找到 310 张真实 card；9 个 LLM judge 对合成攻击的召回 25.8–92.3% [R52]。D10 因此 pin card digest、默认 Background-Check、不把 card 声明当能力证明。
- **C10 过期检索会主动误导。** 17 个真实 helper 签名变更中，stale-only 检索让 Qwen2.5-Coder-7B 15/17、gpt-4.1-mini 13/17 引用过期签名，比 current-only 高 88.2/76.5 个百分点；无检索 0 过期但仅 1/17 通过 [R61]。D4 因此要求证据带 `produced_against` 版本，旧证据不能验收新产物。
- **C11 过度抽象/配置膨胀有真实代价。** OpenHands V0 的 140+ 字段/15 类/2.8K 行导致小改联动故障 [R40]；Ronacher 团队使用 Vercel AI SDK 后「不会再做这个选择」，认为跨 provider 的消息统一「doesn't quite work」，原生 SDK 让缓存/错误更可控 [R56]。D1/D11 因此把 spec 限制为五个切面、SDK 只暴露小而稳定的面。
- **C12 并行的 token 成本可能是数量级的。** Anthropic 报告 multi-agent 约 15× chat token，agent 约 4× chat；同步子 Agent 是瓶颈 [R54]。注意该数字是 multi-agent vs chat，不是 PM+Worker 的成本倍数；不能直接外推 [R54]。D9 因此给每个节点单独预算，并要求 Work 级预算封顶。
- **C13 证据回取本身有开销。** TRACE 在 STALE Type II 上 token 约 2.3×，尽管有效信息可用率 92.6–98.3%、失效信息拒绝率 98.4–99.5% [R45]。D4 因此用句柄/摘要/按需展开，而不是默认回放全文。
- **C14 多 Agent SDK 的成熟度不足。** OpenHands SDK 论文明确「current implementation focuses on single-agent conversations ... coordination mechanisms for multi-agent collaboration require further design」[R40]。这说明 D9 不能假设现成 SDK 能替我们解决多 Agent 编排。
- **C15 依赖捕获不完整会破坏增量正确性。** Skyframe 把未注册读取称为 unregistered dependency，可能导致 incorrect incremental builds；失效是 all-or-nothing；rustc 的 red-green 依赖读取顺序错乱会导致 ICE [R63]。D5 因此把「哪些字段进入 hash」当正确性问题，而不是性能优化。
- **C16 证明结果只是验证者的意见，不是行为正确性的证明。** RFC 9334 的 Attestation Result 由 Verifier 给出，Relying Party 据此决策；Background-Check 模式下 RP 把 Evidence 转交 Verifier，Result 返回 RP；RFC 定义 7 个角色，不使用 endorsed/unendorsed claims 术语 [R36]。原核查把 RFC 9334 标为 wrong，本节只采用修正后的角色模型，不采用原 claim 的「Attester 自签/Verifier 自行采集」表述。D4 因此把 attestation 当「证据链完整性」，不当「语义正确性」。

**证据强度说明**

- A 级：同行评审论文/规范/官方文档 + 本地源码核对（如 [R31][R32][R35][R36][R40][R41][R42]）；可直接支撑机制选择，但不自动外推到 Kiana 任务分布。
- B 级：厂商产品文档/工程博客（如 [R20][R21][R22][R54]）；支撑「存在这种机制」，不支撑「这种机制一定更好」。
- C 级：单基准/构造实验（如 [R46][R47][R49]）；只支撑条件性结论，必须写明条件。
- D 级：二手综述/推论（如 [R62] 的部分表述、[R56] 的「自己驱动 loop」）；不进入决策依据，只在附录说明。

## 设计决策（D1, D2...）

**总体结构**

```text
声明层  AgentProfileSpec（不可变文件/注册表项）
          │ resolve（模型别名、工具/技能、MCP 描述符、策略、隔离）
          ▼
解析层  EffectiveProfile + ProfilePin(id, revision, hash_v2, snapshot)
          │ 派发时写入
          ▼
协议层  WorkRequestV2 ──► Worker/Runtime/Remote Agent ──► WorkEventV2* ──► WorkResultV2
          │                                                               │
          │ 审批绑定 ProfilePin                                            │ 证据绑定 + 独立验收
          ▼                                                               ▼
账本层  Work/Run header（02）                                     acceptance gate（04/06/07）
```

### D1 Profile 是不可变声明 + 解析后的 EffectiveProfile；身份是 `(id, revision, profile_hash)`，不是 name

**决策**

1. `AgentProfileSpec` 不可变。注册表以 `(profile_id, revision: u32)` 为键；同一 `(id, revision)` 的内容不得原地修改。编辑文件必须产生新 revision（严格模式下内容变化但 revision 未变 → `ProfileRevisionImmutableViolation`）。
2. `EffectiveProfile` 在派发前解析所有会影响模型行为或授权的绑定：模型别名→`provider_id + model_id`（若 provider 暴露不可变版本，则含 `model_version`）；工具 allow/deny→具体工具 id + 来源 + schema 摘要；MCP server→传输身份 + 工具描述符摘要；skills→内容摘要；hooks→配置摘要（不含 secret）；permission→规则集摘要 + policy version；context strategy→id/version/params/实现摘要；isolation→模式 + 规范化根路径。
3. `ProfilePin { profile_id, revision, profile_hash, hash_schema, snapshot_ref }` 写入 `WorkRequestV2`、RunRecord、`ApprovalBinding`。`name` 只用于查找/展示/别名，不参与身份判定；但 `name` 可能进入模型可见文本，因此纳入哈希并按 P1 处理（见 D2）。
4. 同名冲突不再静默覆盖：同一来源内同 id/revision 冲突 → 高优先级来源胜出，但产生 `ShadowedProfile { winner, loser, source }` 诊断，并把 loser 摘要写进解析报告；不同 id 同名 → 加载错误（要求显式别名）。
5. 解析结果带 `ProfileSnapshot`（内容寻址）：prompt 文本、工具描述符、skill 正文摘要、strategy 参数、MCP 工具描述/schema、模型解析结果。旧 Run 的 resume/audit 只读 snapshot，不重新解析「最新」。
6. 未解析/不可用的能力在派发前 fail-closed：`CapabilityUnavailable`，不回退到同名或「最新」。

**理由**

- 当前 `AgentDefinition` 只按 name 解析；WorkRequest 只存 `profile: String` 和可选 `profile_hash` [R1][R2]，同名定义被 loader 静默替换 [R2]，无法回答「这次 Run 到底用了哪个定义」。
- 当前 `compute_profile_hash` 用 `Debug` 文本覆盖部分字段，且不覆盖解析后的 MCP 描述/schema、skill 正文、context strategy、远端 endpoint/card [R1][R16]；跨机器/跨版本字节稳定性未定义。
- AgentCore/Temporal 的先例说明「不可变版本 + 固定」是可行方向 [R20][R21]；OpenHands 的「stateless, immutable specifications + 单一可变 state」说明切面化可行，但字段数量要克制 [R31][R40]。
- 02 的 header 单一权威、07 的 WorkReceipt 都需要一个稳定的 profile 归属；name-only 无法支撑审计与重入 [R64][R66]。

**依据**：[R1][R2][R16][R20][R21][R31][R40][R64][R66]

**反面证据与应对**

- **配置膨胀**：OpenHands V0 的 140+ 字段/15 类/2.8K 行是反例 [R40]；Ronacher 也反对过度统一抽象 [R56]。应对：spec 固定为五个切面（runtime/context/capabilities/policy/lifecycle），每切面只允许声明式字段；`extensions` 只能是 `BTreeMap<String, Value>` 且默认不参与授权/哈希；新增字段必须走 schema 版本与评审。
- **快照存储成本**：prompt + 工具 schema + skill 正文可能较大。应对：只存内容寻址 blob，多个 profile 共享；单 Work 只存 `snapshot_ref` 与必要 digest；保留期与 Work 证据保留期一致（02 D9）。
- **解析时机**：启动时解析会拖慢启动；派发时解析会引入延迟。应对：注册表启动时做语法/引用校验，派发前做能力快照与摘要解析；解析结果缓存，按 `(id, revision, environment_epoch)` 失效。
- **name 纳入哈希**：改名会触发 P1，可能让用户觉得「只是改名」。应对：改名同时提供 alias，并把 name 变更明确标为 `BehavioralText`；纯展示标题放 `description`/`title`（P0）。

**被否决的备选**

- 只存 name + revision，不存内容哈希：无法跨机器复现，也无法判断同名覆盖。
- 直接哈希 profile 文件字节：注释/格式/键序噪声会导致无意义漂移。
- 派发时解析「latest」：在途 Run 会随环境漂移，审批与证据失去稳定对象。
- 把完整 AgentDefinition 塞进每个 WorkRequest：账本膨胀，且无法表达解析后的 MCP/模型绑定。

### D2 Profile 变更按 P0–P3 分级；在途 Run 只 pin 不重基，P2 才重新审批

**决策**

1. 变更分四级：

| 级别 | 字段（示例） | 哈希 | 在途 Run | 新 Run | 重新审批 |
|---|---|---|---|---|---|
| P0 外观 | description、title、tags、examples、图标、非授权 `extensions` | 不变 | 继续 | 直接可用 | 否 |
| P1 行为非授权 | prompt 文本、name（模型可见/查找名）、模型目标/解析结果、effort/verbosity、max_turns、默认预算/重试/超时、skills 内容、hook 的非授权元数据 | 变 | 保持 pinned，不中途切换 | 校验后可用 | 否 |
| P2 授权/安全 | 工具集增删/放宽、MCP server 增删或描述符变化、permission mode/规则集、isolation/workspace 根、可注入上下文的 hooks、context strategy、resumable/lifecycle | 变 | 在下一个安全边界停止（下一次工具执行前/下一次模型请求前） | 必须新 Run | 是（仅放宽/新增/权限/隔离/策略；纯收窄可新 Run 但免重审批） |
| P3 身份/退役 | profile id 删除、kind 改变、revision 被撤回、别名指向不存在目标 | 不可解析 | 若 pinned snapshot 仍在且策略允许，允许收尾；否则 typed stop | 拒绝 | 不适用 |

2. **在途 Run 永不修改自己的 `ProfilePin`**。P1/P2 变更只影响新 Run；P2 变更时旧 Run 在安全边界停止，产生 `ProfileDrift { from, to, class, field_deltas, requires_reapproval }`，不把旧 Run 标记为 failed，而是 `Interrupted/Superseded`（见 D12）。
3. **P2 的重新审批**只覆盖受影响的授权面：`ApprovalBinding` 包含 `profile_pin + tool_call_id + args_digest + resource_scope + policy_version`；P2 后旧审批自动 `Stale`，新 Run 需要新审批。纯收窄（如移除工具）不要求重新审批，但必须新 Run，且旧审批不得复用。
4. **P0 不进哈希**；P1/P2/P3 进哈希。哈希变化但 revision 未变视为 P1/P2 的「内容漂移」，严格模式拒绝加载，宽松模式产生 `UnversionedProfileDrift` 并禁止用于新派发。
5. **退役**：`Active → Deprecated { since, replacement, grace_until } → Retired { since }`。Deprecated 对新派发警告并要求 `allow_deprecated=true`（策略可拒绝）；Retired 对新派发拒绝，对已 pinned 的 Run 允许在 grace 内收尾；grace 结束后的 resume 返回 `ProfileRetired`，但保留结果与证据。

**理由**

- 当前 resume 只要 hash 不同就 hard-fail [R3][R16]，是单一极端策略：改一个 description 也可能阻断重入，而换工具/权限却只靠 hash 整体不等。产品界只给出「权限不能升级」「角色只能收缩」的局部规则 [R22][R23]，没有逐字段答案（gap 1/10/20）。因此按「是否改变授权/安全面」切分，是可辩护且可测试的界线。
- Temporal Pinned / AgentCore 固定端点说明在途任务不随新版本漂移是可行语义 [R20][R21]；SemVer 的「已发布版本不可修改、弃用升 MINOR」支持 revision 不可变与弃用生命周期 [R38]。
- 审批绑定 `profileHash` 已在 Kiana 存在 [R4][R9]；把 P2 与审批绑定，能避免「换了工具但沿用旧审批」的漏洞。

**依据**：[R1][R2][R3][R4][R9][R16][R20][R21][R22][R23][R38][R64][R66]

**反面证据与应对**

- **没有实证研究支持逐字段分类**（gap 10/20）：P0–P3 是工程判断，不是论文结论。应对：把分类做成表驱动、可审计的 `drift_policy`；用 D2 的测试矩阵与真实事故回放校准；每季度复核 P1/P2 边界。
- **过度阻断**：prompt 改动是高频操作，如果 P1 也阻断重入，用户会频繁重开 Run。应对：P1 不阻断在途 Run、不要求重审批，只要求新 Run；resume 时如果 pinned snapshot 仍可用，允许继续用旧 prompt 收尾。
- **P2 过宽**：MCP 描述变化可能只是文案，却触发重审批。应对：只对「在 allowlist 中且被本次 Run 调用过/计划调用」的工具描述符变化触发 P2；未使用工具的描述变化记录为 `LatentCapabilityDrift`，不阻断当前 Run，但阻止新派发直到解析完成。
- **P3 收尾风险**：退役后继续跑旧 snapshot 可能违反组织策略。应对：`grace_until` 与 `allow_retired_resume` 双开关，默认 grace 7 天（可配置），策略可立即 Retired。
- **哈希与 revision 双轨**：用户可能只改文件不改 revision。应对：严格模式拒绝；宽松模式记录 `UnversionedProfileDrift` 并只允许读取/审计，不允许新派发。

**被否决的备选**

- 所有 hash 变化一律 hard-fail（现状）：过于粗糙，P0/P1 会制造无意义中断。
- 所有 hash 变化都容忍：会让工具/权限/策略变更绕过审批。
- 让用户逐字段配置失效策略：配置爆炸，且用户无法预知组合后果。
- resume 时自动 rebase 到新 profile：会在同一 Run 内改变行为与授权，破坏审批语义。

### D3 Work 协议 v2：最小信封 + 声明式结果 + 显式取消/错误；结果永远不是授权

**决策**

1. **信封**（所有消息共有）：

```rust
pub const WORK_PROTOCOL_V2: &str = "kiana.work/2";

pub struct WorkEnvelope {
    pub protocol: &'static str,          // "kiana.work/2"
    pub work_uid: WorkUid,              // 稳定身份（02）
    pub work_id: i64,                   // 会话内 id
    pub run_id: RunId,                  // 本次尝试
    pub call_id: CallId,                // 幂等/关联键，客户端生成
    pub sender: PrincipalId,            // PM/父 Run/远端 agent
    pub receiver: PrincipalId,          // profile pin 或远端 endpoint
    pub profile_pin: ProfilePin,        // 见 D1
    pub plan_revision: Option<PlanRevisionRef>, // 06
    pub task_id: Option<TaskId>,        // 06
    pub attempt_id: Option<AttemptId>,  // 06
    pub parent: Option<CallRef>,        // 父 call_id
    pub created_at_ms: i64,
    pub deadline_ms: Option<i64>,
    pub budget: Budget,                 // 多维预算（与 07 D8 对齐）
    pub idempotency_key: String,        // 由 work_uid+run_id+call_id 派生
    pub extensions: BTreeMap<String, JsonValue>, // 非授权，允许前向兼容
}
```

2. **请求**：`WorkRequestV2` 在信封上携带 `objective/done_when/constraints/scope/acceptance_criteria/output_contract/input_refs`。业务字段以 05 D4 与 07 D2 的 `DelegationEnvelope` 为准；本模块不重复定义派工语义，只定义传输信封与校验结果。runtime 必须补齐的 8 项（task/run id、base revision、上下文快照、权限、deadline、ticket、receipt schema、证据账本）由 runtime 注入，模型不可伪造 [R65]。
3. **事件**：`WorkEventV2 { seq, at_ms, run_id, call_id, stream_id, kind }`。`kind` 至少包含：

```rust
pub enum WorkEventKindV2 {
    Created,
    Started { profile_pin: ProfilePin },
    Progress { phase: Phase, summary: Option<BoundedText>, usage_delta: Usage },
    AwaitingInput { kind: AwaitingKind, prompt: BoundedText }, // UserInput/Auth/Approval
    Evidence { evidence: EvidenceRef },
    Artifact { artifact: ArtifactRef },
    Terminal { status: TerminalStatus, final_seq: u64 },
}
```

   `seq` 在 `(run_id, stream_id)` 内单调；`Terminal` 必须最终送达，事件可丢但必须可通过 `GetRun`/账本对账；重复投递按 `(run_id, seq)` 幂等。流式是 best-effort，终态是 reliable。
4. **取消**：

```rust
pub enum CancelMode {
    Interrupt, // 停止当前 turn/tool，Run 保持可恢复；本地必须在下一次模型请求前生效
    Stop,      // 终态 Cancelled；不可恢复；迟到结果只作历史
}
```

   `Interrupt` 对本地 Agent 映射 `CancellationToken`；对远端 A2A，若能力协商 `supports_interrupt=false`，返回 `UnsupportedCapability`，调用方只能 `Stop`（见 D10）。`Stop` 后到达的事件/结果写入 `LateResultArchived`，不复活 Run，不改 header/tip（与 02 D4 对齐 [R64]）。
5. **错误**：`WorkError { class: WorkErrorClass, retriable: bool, retry_after_ms: Option<u64>, diagnostic_id: DiagnosticId, message: BoundedText }`；`WorkErrorClass` 至少包含 `Transport/Protocol/Unauthorized/ProfileDrift/BudgetExceeded/Cancelled/PolicyDenied/Timeout/RemoteRejected/Internal`。禁止只返回自由文本错误；错误类决定 scheduler 是否重试（本模块只声明，不执行调度）。
6. **结果**：

```rust
pub struct WorkResultV2 {
    pub protocol: &'static str,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub call_id: CallId,
    pub terminal: TerminalStatus,          // Completed/Partial/Failed/Cancelled/Interrupted
    pub receipt: WorkReceipt,              // 07 D11 的业务回执，不重复定义
    pub conclusion: BoundedText,           // 结论
    pub evidence: Vec<EvidenceRef>,        // 证据定位
    pub produced_against: Vec<ArtifactDigest>, // 结论适用的产物版本
    pub unknowns: Vec<Unknown>,            // 未知项
    pub acceptance_report: Option<AcceptanceReport>, // 由独立验收门填；agent 不得自填 Passed
    pub usage: Usage,
    pub profile_pin: ProfilePin,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub non_authoritative: bool,            // 恒为 true；授权只在审批/策略层
}
```

   `terminal=Completed` 只表示「执行完成并提交」，不表示 `Accepted`；`acceptance_report` 只能由验收门写入。结果中不得携带权限授予、令牌、审批通过声明；如需权限，必须发 `AwaitingInput{Approval}` 或 `NeedsPermission` 事件，由审批中心处理。

7. **版本协商**：连接建立时交换 `supported_protocol_versions`；双方取最高公共版本。v1 与 v2 的 adapter 必须并存至少一个 minor 周期；v2 的新增字段只允许可选字段 + `extensions`，请求结构使用 `deny_unknown_fields` 防止「字段走私」；事件/结果允许未知可选字段并记录。

**理由**

- 当前 `WORK_PROTOCOL_VERSION=1`；`WorkEventKind` 只有 `Created/Started/AcceptanceEvaluated/Terminal` 四种，缺 `call_id/sender/receiver/stream_id`、缺 interrupt/stop 区分、错误只有字符串；`WorkResult` 有 `evidence/acceptance` 但没有 `conclusion/produced_against/unknowns` 的结构化契约 [R1]。05/07 已经定义了回执与派工的业务字段 [R65][R66]，本模块应补「传输/生命周期/证据」而不是另起一套。
- Codex collab 工具证明 `interrupt=true/false`、`wait(timeout)`、`close` 返回 previous_status 是可用的最小状态机 [R24]；Claude Code 的 result header 证明「结果不具授权」必须显式 [R22]。
- A2A 的 Task/Artifact 没有 budget/usage/证据定位/返回 schema，核心 proto 也没有 per-task budget [R32]，所以不能直接把 A2A 当内部协议。
- 02 D4 的 `LateResultArchived` 与 06 D7 的「Accepted 只由验收 gate 写」要求协议层区分「执行完成」与「验收通过」 [R64][R67]。

**依据**：[R1][R8][R22][R24][R32][R64][R65][R66][R67]

**反面证据与应对**

- **字段膨胀**：协议每加一个字段都增加序列化/兼容成本。应对：信封固定，业务字段引用 05/07 的类型；新增字段只进 `extensions` 或下一 minor；`deny_unknown_fields` 只用于请求，事件/结果向前兼容。
- **事件丢失**：流式事件可能丢。应对：终态 + 账本对账；`GetRun` 返回 `last_seq/terminal`；事件只用于进度展示，不作为验收依据。
- **取消语义不一致**：远端可能不支持 interrupt。应对：能力协商显式声明；不支持就返回 typed `UnsupportedCapability`，不假装成功；调用方选择 Stop 或等待。
- **错误分类被滥用**：把权限错误标成 Transport 可重试会导致绕过。应对：错误类由 runtime/协议层生成，模型不能自填；`Unauthorized/PolicyDenied` 一律 `retriable=false`；重试只由 scheduler 按类决定。
- **结果自填 acceptance**：模型可能伪造 `acceptance_report`。应对：该字段只在验收门写入；协议层在接收结果时清空/拒绝 agent 填写的 `Passed`；`non_authoritative=true` 强制。

**被否决的备选**

- 直接把 A2A Task 当内部 Work 协议：缺预算/证据/验收/归属，且 id 由服务端生成。
- 把 MCP 当 Agent 协议：MCP 是工具级，没有 Work 生命周期/取消语义/结果验收。
- 自由文本结果 + 人工解析：不可验证、不可幂等、不可审计。
- 只加一个 `protocol: u32` 的 opaque JSON：无法区分字段语义，无法做前向兼容与错误分类。

### D4 结果是声明，证据是绑定；第三方默认 Background-Check，模型评审只做残余

**决策**

1. **结果分层**：`WorkResultV2` 是声明；`WorkReceipt` 是执行者自述；`EvidenceRef` 是定位；`EvidenceBinding` 是密码学/摘要绑定；`AcceptanceReport` 是独立验收门的结论。五者不得混用。
2. **证据类型**（复用 07 的 `ArtifactRef/FileRef/CommandRef/TestRef`，本模块新增两种绑定）：

```rust
pub enum EvidenceRef {
    Artifact(ArtifactRef),          // path/name + digest
    File(FileRef),                  // path + line + sha256
    Command(CommandRef),            // argv/cwd/exit/tool_call_digest/env_digest
    Test(TestRef),                  // command/exit/output_digest/env/artifact_digests
    RemoteStatement(RemoteStatementRef), // 远端返回的 statement digest + card digest + key id
    Approval(ApprovalRef),          // approval_id + args_digest + profile_pin
}

pub struct EvidenceBinding {
    pub statement: InTotoStatement, // subject = 产物 digest；predicate = 结论/证据/未知
    pub signer: SignerId,
    pub signature: Option<Signature>, // 本地可签；远端可选
}
```

3. **验证顺序**：先确定性、后模型；先本地、后远端。
   - 工具回执：重新计算 `args_sha256/output_sha256/seq`，对不上 → `Failed/Unverified`；现有 `acceptance.rs` 已实现该语义 [R10]。
   - 文件/产物：按 git OID 或 sha256 校验；`produced_against` 与当前版本不一致 → `Unverified`，不静默复用。
   - 测试：`TestRef` 必须绑定实际命令、退出码、输出摘要、环境摘要与产物摘要；没有这些 → `Unverified`。
   - 远端：默认 **RATS Background-Check**——本地 Relying Party 接收远端 Evidence，转交本地 Verifier，Verifier 返回 Attestation Result；远端自签 statement 只作 supporting evidence，不能单独把结果提升为 Passed [R36]。
   - 模型评审：只在确定性检查无法判定的残余上使用；记录 judge 模型、上下文、评分；不得作为唯一依据 [R49][R59][R60]。
4. **in-toto 语义**：`subject` 用 digest 匹配产物，name 可选；`subject` 假定不可变；产物变化后旧 attestation 不再匹配 [R35]。Kiana 自定义 predicate 命名空间（提案）：`https://kiana.dev/attestation/work-evidence/v1`；predicate 包含 `profile_pin/receipt_digest/conclusion/unknowns/acceptance_inputs`。这是设计提案，不是已有标准。
5. **验收状态**：`Passed | Failed | Unverified`；`Unverified` 绝不自动晋升，只能触发补证、重派或升级人工。`Completed` 的 Worker 结果最高只能到 `Submitted`；`Accepted` 只能由 04/06/07 定义的独立 gate 写 [R64][R65][R67]。
6. **防伪边界**：本地 runtime 对 `WorkResultV2` 计算 `result_digest` 并写入账本；远端结果的 `card_digest/statement_digest` 与本地绑定表比对；任何 digest 不匹配 → `RemoteEvidenceMismatch`，结果保留为历史但不参与验收。远端不得写本地 Work 状态。

**理由**

- Kiana 已有 runtime 盖戳的确定性验收与 `UNVERIFIED` 默认 [R10]，应扩展而不是替换。
- A2A 的 JWS 只覆盖 card，不覆盖后续 artifacts/result；artifact 只有 parts/metadata [R32]；in-toto 的 subject-digest 正好补上「结果绑产物」；RATS 的角色分离补上「谁有权说验证通过」 [R35][R36]。
- 证据句柄/按需回取有收益但有成本：Handoff 43% token/41% wall-clock 节省 [R44]；TRACE 约 2.3× token [R45]；因此只绑定摘要与句柄，不默认回放全文。
- MCP 工具描述不可信、AgentCard 可被操纵 [R51][R52]；因此「远端说的」只能是证据，不能是验收。

**依据**：[R7][R10][R32][R35][R36][R44][R45][R49][R51][R52][R59][R60][R64][R65][R67]

**反面证据与应对**

- **Attestation 不能证明语义正确**：RFC 9334 的 Attestation Result 是 verifier 的意见，不是行为正确性的证明 [R36]；远端可以在合法签名下返回错误答案。应对：确定性锚点（测试/产物/命令）优先；语义正确性交给独立验收 gate 与人工抽检；不把「签名有效」当「答案正确」。
- **模型评审不可靠**：judge 分数可差 5 分、存在 self-preference、intrinsic self-correction 不可靠 [R59][R60]。应对：至少一个确定性检查；judge 只处理残余；同一模型盲审不算独立；高价值/不可逆交付人工抽检。
- **证据成本**：全量保存 transcript 会推高 token/存储。应对：句柄 + 摘要 + 按需展开；原始轨迹留在 session/账本，不进 PM 上下文；证据保留期与 Work 保留期一致 [R64]。
- **远端不提供证据**：A2A 核心规范没有证据字段 [R32]。应对：本地契约要求 `RemoteStatementRef`，缺失则 `Unverified`；在 AgentCard 的 `extensions` 中声明能力，但不把声明当保证；不支持证据的远端只能做低风险任务。
- **in-toto predicate 非标准**：自定义 predicate 可能不被外部工具识别。应对：作为 Kiana 内部格式；对外导出时可映射到通用 `subject + predicateType`，不声称是标准。

**被否决的备选**

- 相信远端签名/自签结果：签名只证明来源，不证明正确性；A2A card 签名不覆盖 result。
- 要求 TEE/硬件远程证明：当前产品/生态不支持，成本过高；RATS 也不强制硬件。
- 把完整 transcript 当证据：成本高、含敏感信息、难以验证；只保留句柄与摘要。
- 用 LLM judge 作唯一验收：证据不足且偏差已测量。

### D5 profileHash v2：封闭 canonical 对象 + kiana-json + digest 绑定；不用 Debug 文本

**决策**

1. **对象**：`canonical_profile_v2(effective)` 是封闭、排序、无浮点歧义的对象：

```text
{
  "hash_schema": 2,
  "id": "...", "revision": 7, "kind": "Worker",
  "name": "...",                         // 可能模型可见，P1
  "prompt": {"digest": "sha256:...", "format": 3},
  "model": {"provider": "...", "model": "...", "version": "..."},
  "tools": [{"name": "...", "origin": "builtin|mcp|extension", "schema_digest": "..."}], // sorted
  "mcp_servers": [{"id": "...", "transport_digest": "...", "descriptor_digest": "..."}], // sorted
  "skills": [{"id": "...", "content_digest": "..."}], // sorted
  "hooks": [{"id": "...", "config_digest": "...", "authority": true|false}], // sorted
  "permission": {"mode": "...", "rules_digest": "...", "policy_version": 2},
  "context_strategy": {"id": "...", "version": "...", "params_digest": "...", "impl_digest": "..."},
  "isolation": {"mode": "...", "roots": ["..."], "read_only": false}, // roots normalized, sorted
  "lifecycle": {"resumable": true},
  "extensions_authority": [{"key": "...", "value_digest": "..."}] // sorted; 默认空
}
```

2. **规范化**：用 `BTreeMap`/有序数组构造对象；数字先走 `kiana_json::format_js_number`，字符串按 UTF-8；最后 `kiana_json::stringify` + `sha256_hex`。禁止 `Debug`、禁止 `serde_json::to_string` 直接产出持久化字节（硬约束 #3 [R18]）。`profile_hash_v2 = "kiana.profile.v2:" + hex`，同时存 `hash_schema=2`。
3. **纳入/排除**：
   - 纳入：所有会改变模型可见输入、工具/权限面、隔离边界、上下文策略、可恢复性的声明与解析结果。
   - 排除：secret 值（只存名称/引用）、时间戳、解析耗时、UI 颜色/图标、非授权 `extensions`、运行时预算（属于 Run 参数，记录在 WorkRequest/账本，不进 profile 身份）。
   - `description` 不纳入；`name` 纳入（可能出现在 prompt/工具选择中），按 P1。
4. **解析快照**：哈希输入不只依赖「配置文件」，还依赖 `ProfileSnapshot` 中的解析结果；旧 Run 用 snapshot 重算哈希，不重新访问网络/最新 MCP。
5. **版本化**：`hash_schema` 是哈希算法/字段集的版本。任何字段集/规范化变化必须升 `hash_schema`，旧 hash 保留为 `profile_hash_v1` 或 `profile_hash_v2_legacy`，迁移时双写；禁止在同一 schema 下静默改变字段。
6. **迁移**：v1 记录读取时，若定义可解析，计算 v2 并写 `{v1_hash, v2_hash, migrated_at}`；resume 比较 v2；旧审批只在 `legacy_accepted=true` 且未发生 P2 时继续有效，否则要求重审批。迁移不修改原始记录，只加字段（02 D8 的迁移/回滚原则 [R64]）。
7. **诊断**：提供 `profile diff --from <hash> --to <hash>`，输出字段级 delta 与 P 级别；哈希不匹配时错误信息必须包含可读 delta，不能只报「hash changed」。

**理由**

- 当前 `compute_profile_hash` 用 `serde_json::json!` + `Debug` 文本，注释只承诺同版本可复现；不覆盖 kind/capabilities/hooks、解析后的 MCP 工具描述/schema、skill 正文、context strategy、远端 card/endpoint [R1][R16][R67]。跨机器/跨版本不稳定。
- in-toto 的「subject 按 digest 匹配、假定不可变」要求哈希对象是稳定、可复算的 [R35]；`kiana-json` 是仓库已有的字节稳定层（硬约束 #3）[R18]；A2A 用 JCS 只解决 card 签名，不解决 profile 哈希 [R32]。
- 构建系统的教训：依赖捕获不完整会导致 incorrect incremental builds [R63]；profile 哈希同理，漏字段会让「同 hash 不同行为」。
- AgentCore/Temporal 不提供内容哈希，但提供「不可变版本 + pin」的语义 [R20][R21]；Kiana 需要内容哈希来跨机器复现与审批绑定。

**依据**：[R1][R16][R18][R20][R21][R32][R35][R63][R67]

**反面证据与应对**

- **规范化脆弱**：任何字段/顺序/数字格式变化都会改变 hash。应对：金标向量（固定输入→固定 hex）、跨平台/跨版本测试、`hash_schema` 版本化、CI 里跑 `kiana-json` 兼容性；新增字段必须同 schema 评审。
- **MCP 描述符抖动**：服务器更新描述/schema 会导致 hash 变化，可能频繁触发 P2。应对：只把「allowlist 中且实际使用」的工具描述符纳入 P2；未使用工具只记 `LatentCapabilityDrift`；snapshot 缓存；`profile diff` 解释。
- **快照不可用**：旧 Run resume 时 snapshot 被 GC。应对：证据/快照保留期与 Work 保留期一致；GC 前检查引用的 run；不可用时返回 `ProfileSnapshotMissing`，要求新 Run 而不是猜测。
- **迁移双写成本**：v1/v2 双写增加账本体积。应对：只对新写入双写；旧记录惰性迁移；迁移一个 Work 即删旧字段？不，保留审计；设置迁移截止版本。
- **跨语言**：如果 SDK 用其他语言实现，必须复用同一 canonical 规范。应对：发布测试向量与 JSON schema；不承诺跨语言除非通过向量。

**被否决的备选**

- 继续用 `Debug` 文本：跨版本/跨机器不可控，且字段集不可审计。
- 只哈希声明不哈希解析结果：无法发现 MCP/模型/别名漂移。
- 哈希所有东西（含时间戳/环境）：不可复现、无意义漂移。
- 用 JCS RFC 8785 作为第二套 canonicalizer：与 `kiana-json` 重复，且仓库已有硬约束。

### D6 注册表：来源分层、revision 单调、弃用/退役有状态；name 只是别名

**决策**

1. **来源与优先级**：内置 < 插件 < 用户 < 项目 < 策略 < 显式 flag。同一 `(id, revision)` 多来源冲突时高优先级胜出，但保留 `ShadowedProfile` 诊断与 loser digest；同一来源内同 id/revision 内容冲突 → 加载错误。不同 id 同名 → 要求显式 alias，否则加载错误。
2. **revision**：每个 id 的 revision 单调递增、不可复用；发布后不可变。文件编辑产生新 revision（由 registry 分配或作者显式写）；严格模式下「内容变、revision 未变」拒绝加载。
3. **lifecycle**：

```rust
pub enum ProfileLifecycle {
    Active,
    Deprecated { since: i64, replacement: Option<ProfileRef>, grace_until: Option<i64> },
    Retired { since: i64 },
}
```

   Deprecated：新派发警告，策略可要求 `allow_deprecated`；Retired：新派发拒绝；已 pinned 的 Run 在 grace 内可收尾，grace 后 resume 返回 `ProfileRetired`，结果保留。
4. **alias**：`ProfileAlias { alias, target: ProfileRef, revision_range: Option<RangeInclusive<u32>> }`；别名解析结果写入 `ResolutionReport`，并在派发时固定为具体 `(id, revision)`。`latest`/`default` 只允许在「创建新 Work」时解析一次，resume 永不重新解析。
5. **解析报告**：`ResolutionReport { requested, resolved, source, shadowed: Vec<ShadowedProfile>, warnings, lifecycle }`；TUI/RPC 显示；`/profile why <name>` 解释为什么解析到这个定义。
6. **kind**：`Pm | Worker | SubPm | Remote | Verifier | HumanGate`；kind 改变属于 P3（身份变化），不允许在同一 id 下静默改。

**理由**

- 当前 loader 先内置、再按 plugin<user<project<policy 排序合并，同名静默替换 [R2]；没有 revision 单调、弃用、退役、别名解析报告，导致「改了一个同名文件，旧 Work 重入行为变了」。
- AgentCore 的不可变版本 [R20]、Temporal 的 Draining [R21]、SemVer 的「已发布不可修改、弃用升 MINOR」[R38] 都支持「版本不可变 + 弃用有生命周期」。
- Codex role loader 的分层加载、同层重名 warn 后跳过，是「不静默覆盖」的本地先例 [R23]。

**依据**：[R2][R20][R21][R23][R38][R64]

**反面证据与应对**

- **仪式感**：个人用户只想写一个 md，不想管 id/revision。应对：作者可省略 id，registry 由文件名派生 `id=name`，revision 自动递增；严格模式只在 CI/策略环境开启；UI 默认显示解析后的名字与 revision。
- **别名混乱**：name、alias、id 三套概念。应对：对外只承诺「alias 是查询，pin 是身份」；文档/错误信息统一用 `id@revision#hash`；`/profile why` 解释。
- **弃用误伤**：Deprecated 仍可用于旧 Run，但新派发警告可能被忽略。应对：策略层可把 Deprecated 升为拒绝；警告写入审计；`allow_deprecated` 需显式配置。
- **Retired 后证据不可用**：退役清理可能删除 snapshot。应对：Retired 只影响新派发，不删 snapshot；GC 与 Work 保留期绑定（02 D9）。

**被否决的备选**

- name-only 注册表：无法区分同名覆盖，无法稳定审计。
- 自动 latest：在途 Run 会漂移，审批对象不稳定。
- 立即 Retired/删除：会破坏历史证据与重入。
- 无诊断的静默覆盖（现状）：用户无法知道实际用了哪个定义。

### D7 能力是类型化描述符 + 摘要；MCP `tools/list_changed` 触发 profile 失效；未知能力 fail-closed

**决策**

1. **描述符**：

```rust
pub struct CapabilityDescriptor {
    pub id: CapabilityId,                 // 稳定 id，如 "shell.exec" / "mcp.server.tool"
    pub version: Version,                 // SemVer；内置工具可用 contract_version
    pub kind: CapabilityKind,             // Tool | Skill | RemoteAgent | HumanGate
    pub input_schema_digest: Digest,
    pub output_schema_digest: Digest,
    pub evidence_obligations: Vec<EvidenceKind>, // 该能力必须产出哪些证据
    pub budget_class: BudgetClass,        // Cheap | Standard | Expensive
    pub trust: TrustRequirement,          // Local | Verified | ThirdParty
    pub deprecation: DeprecationState,    // Active/Deprecated/Retired
    pub source: CapabilitySource,         // Builtin | McpServer(id) | Skill(id) | A2A(endpoint)
}
```

2. **发现**：内置工具从代码注册表导出；MCP 通过 `tools/list` 分页拉取，对每个工具计算 canonical 描述符摘要（name/title/description/inputSchema/outputSchema/annotations 都进入，因为都是模型可见输入；annotations 不可信但仍影响模型）；skills 计算内容摘要；A2A 计算 AgentCard 的 JCS 规范化摘要（排除 signatures）。所有摘要用 `kiana-json`。
3. **失效联动**：MCP `notifications/tools/list_changed` → 去抖/限流后重新 `tools/list` → 比较每个工具的 `descriptor_digest` → 受影响 `EffectiveProfile` 标记 `CapabilityDrift`。若工具在 profile allowlist 且被当前 Run 调用过/计划调用 → P2（停止在途、要求新 Run/重审批）；否则 `LatentCapabilityDrift`（新派发先解析，旧 Run 继续）。不允许「自动采纳新工具」。
4. **版本/弃用**：能力用 SemVer；新增兼容能力升 MINOR，破坏性变更升 MAJOR，修复升 PATCH；Deprecated 必须在 MINOR 声明，Retired 进入 `Retired` 状态并保留至少一个 grace 周期（与 D2 一致）。内置工具无外部版本时用 `contract_version` 单调整数。
5. **未知能力**：profile 引用的能力不在 registry、版本不满足范围、或摘要校验失败 → 派发前 `CapabilityUnavailable`，fail-closed；不得按名称模糊匹配，不得回退「同名最新」。
6. **快照**：`CapabilitySnapshot { descriptors, digests, fetched_at, server_identity }` 内容寻址；旧 Run 用快照，不重新拉取；新派发用新快照。快照保留期与 Work 一致。
7. **信任**：MCP annotations 明确不可信 [R33]；AgentCard skills 是描述性 [R32]；这两类只作为「候选能力」，实际授权仍由 profile/approval 决定。第三方能力的 `trust=ThirdParty` 时，`evidence_obligations` 至少包含 `RemoteStatement`，否则只能用于低风险任务。

**理由**

- 当前 `AgentDefinition.capabilities: Vec<String>` 解析后未使用 [R2]；MCP client 支持 `list_changed` capability 与分页 `list_tools`，但没有把变化关联到 profile/审批 [R17]。这意味着工具集变化不会触发任何失效，存在「描述符 rug pull」风险。
- MCP 工具描述是模型可见输入且可被投毒：22.9% 攻击成功率、12.1% secret 外泄 [R51]；正则描述扫描不足以防御 [R51]。因此必须把描述符摘要纳入 profile 哈希/漂移。
- A2A AgentCard 的 skill 只有描述性字段，capabilities 只有布尔，没有预算/结果 schema [R32]；SECCARD 证明 card 可被操纵 [R52]。因此能力发现不等于能力保证。
- SemVer 提供弃用/版本语义 [R38]；AgentCore/Temporal 提供版本生命周期先例 [R20][R21]。

**依据**：[R2][R17][R20][R21][R32][R33][R38][R51][R52][R66]

**反面证据与应对**

- **抖动/DoS**：恶意 MCP server 可频繁 `list_changed` 触发重新拉取。应对：每 server 去抖（如 5s）、限流、最大工具数、摘要比较后才失效；异常频率计入诊断并可禁用 server。
- **描述变更噪声**：只改 description 也触发 P2 可能过严。应对：只有「实际使用/计划使用」的工具触发 P2；其余 latent；`profile diff` 显示变更；策略可调。
- **SemVer 过重**：本地工具没有版本。应对：内置用 `contract_version`；只有跨进程/第三方能力强制 SemVer。
- **快照存储**：大量工具 schema 会占空间。应对：内容寻址去重；只存 digest + schema blob；保留期与 Work 一致。
- **能力与权限混淆**：发现能力不等于授权。应对：`CapabilityDescriptor` 只描述「能做什么」，`EffectiveProfile`/approval 决定「允许做什么」；`CapabilityToken` 只能 `narrow()`（07 D7 [R66]）。

**被否决的备选**

- 保留 `Vec<String>` 自由能力：无法版本化、无法失效、无法验证。
- 只哈希工具名：描述/schema 变化不会触发漂移。
- 相信 MCP annotations/AgentCard：二者都不可信。
- 自动采纳 `list_changed` 的新工具：等于让服务器扩大 Agent 权限。

### D8 Context Strategy 是编译器内的纯变换插件；输出必须被校验并纳入最终 attestation

**决策**

1. **契约**：

```rust
pub trait ContextStrategy {
    fn descriptor(&self) -> StrategyDescriptor; // id/version/params_digest/impl_digest/nondeterministic
    fn transform(&self, input: StrategyInput<'_>) -> Result<StrategyOutput, StrategyError>;
}

pub struct StrategyInput<'a> {
    pub profile: &'a ProfileView,          // 只读，已解析
    pub work_view: &'a ScopedWorkView,     // 12 的作用域投影，只读
    pub turn: &'a TurnInput,
    pub budget: Budget,
    pub evidence: &'a dyn EvidenceResolver, // 只读句柄；受工作域/信任级别限制
}

pub struct StrategyOutput {
    pub message_delta: Vec<Message>,       // 只允许 user/assistant/tool 角色，不允许 system
    pub state_patch: StrategyStatePatch,   // 只能是 Work-scoped state
    pub evidence_refs: Vec<EvidenceRef>,   // 只能引用 input 中可见的句柄
    pub diagnostics: Vec<Diagnostic>,
}
```

2. **禁止**：插件不得发 provider 请求、不得写 session/JSONL、不得修改 tool schema、不得注入 system 消息、不得读取未授权的 Work/文件、不得修改 attestation 字段、不得自行压缩后「替换」编译器预算。违反 → `StrategyRejected`，零请求。
3. **编译器位置**：在 12 的固定顺序中，策略在「作用域投影 + ephemeral 附加」之后、「预算裁剪/压缩循环」之前被调用一次；编译器对输出做：
   - 角色/来源校验（不可信内容不得成为 system；I7 [R7]）；
   - 作用域校验（只允许当前 Work 的消息；I1/I2/I11 [R7]）；
   - 预算校验（超出则编译器裁剪，插件不能强制超窗）；
   - 证据校验（`evidence_refs` 必须是 input 可见句柄，否则丢弃并诊断）；
   - 记录 `descriptor_digest + output_digest` 到 `ContextRevision`；
   - 最终 transform 后计算 `RequestAttestation`（digest 覆盖 messages + tools + strategy descriptor）[R7][R68]。
4. **状态**：`StrategyStatePatch` 只能写 Work-scoped custom entry（如 `kiana.work.strategy_state`），按 `(work_uid, strategy_digest)` 键；不得写全局 compaction entry；切换 Work 不共享状态。与 12 的 `kiana.work.context_checkpoint` 分离 [R5][R68]。
5. **进程边界**：第一方插件可 in-process（trait）；第三方插件必须在沙箱/独立 worker 中运行，只接收序列化 `StrategyInput`，返回 `StrategyOutput`，不能访问 session/文件系统/网络，除非显式授予 `EvidenceResolver` 的只读范围。沙箱能力用 `CapabilityToken`（07 D7）约束。
6. **确定性**：`descriptor.nondeterministic: bool`；模型驱动的策略必须显式声明，并记录 `model_id/prompt_digest/seed`（若有）。编译器对确定性策略校验 `output_digest` 可复算；非确定性策略只保证 attestation 覆盖实际输出，不承诺 replay。
7. **默认**：没有声明策略时使用 12 的 L0（observation masking / 最小压缩），不默认启用 LLM 摘要；策略可关闭，回退 L0。

**理由**

- 12 已确立「所有 Provider 请求只能由 ContextCompiler::compile 产出」与每请求 attestation [R68]；如果 Context Strategy 能在编译器外拼消息，就绕过 I1/I3/I10 [R7]。当前 attestation 自签自验，只作诊断/防篡改，不作独立控制 [R14]；因此更要把插件限制在编译器内，而不是给插件发「证明」。
- 产品界没有 context-strategy attestation 的先例：OpenHands 的 `CondensationEvent` 只写未签名事件日志 [R31]；Mastra processors 是程序化 hook [R30]。Kiana 需要自建。
- 压缩/摘要的收益有条件：masking 与 summarization 相当 [R42]，token 节省不一定更快 [R43]，证据回取有 2.3× token 成本 [R45]。因此策略必须是可替换、可关闭、可测量的，而不是默认复杂化。
- 12 D8 的证据句柄与 D9 的 digest 完整性提供了现成接口 [R68]；本模块只定义插件边界，不重复编译器实现。

**依据**：[R5][R7][R14][R30][R31][R42][R43][R45][R68]

**反面证据与应对**

- **纯变换限制过强**：检索/记忆策略需要 IO。应对：通过 `EvidenceResolver` 提供受控只读接口，声明读取范围与预算；插件只拿句柄/片段，不直接读文件系统；需要写记忆时只能写 Work-scoped state。
- **非确定性不可复现**：模型压缩每次不同。应对：声明 `nondeterministic`；记录模型/prompt/seed；attestation 覆盖实际输出；回放只做 best-effort；关键验收用确定性检查。
- **沙箱成本**：第三方插件沙箱增加部署复杂度。应对：默认只允许第一方 in-process；第三方 opt-in，失败则拒绝加载；沙箱崩溃不影响主循环（独立进程/worker）。
- **插件偷看其它 Work**：`ScopedWorkView` 必须由编译器构造，不能由插件查询 store；`EvidenceResolver` 只解析当前 Work 可见句柄；跨 Work 引用需显式 detached 标记 [R7]。
- **attestation 自签限制**：即使插件不绕过，自签仍不能证明「无人篡改」[R14]。应对：把 attestation 定位为诊断/防误用，不宣称独立控制；需要强保证时用独立 verifier/签名链（D4）。

**被否决的备选**

- 插件拥有 provider loop：会绕过编译器与 attestation。
- 插件直接写 session/JSONL：破坏账本与作用域。
- 给插件输出签名、由插件自证：签名主体错了；应签最终请求。
- 允许插件注入 system 消息：违反 I7 信任表 [R7]。

### D9 编排模式挂在 06 的 PlanRevision 上；节点承载遵循 02/07；默认单 Agent，并行/评审/动态按准入开启

**决策**

1. **不新建 Plan 对象**。`OrchestrationPolicy` 是 06 `PlanRevision` 的一个字段：

```rust
pub struct OrchestrationPolicy {
    pub pattern: Pattern,
    pub admission: AdmissionCaps,
    pub verifier: Option<VerifierSpec>,
    pub compensation: CompensationPolicy,
}

pub enum Pattern {
    Sequential,                 // 默认；等价于现有 stages 的泛化
    Parallel { max_parallel: u8 },
    Dag { max_nodes: u16 },     // 只允许无环；边语义由 06 定义
    ReviewLoop { max_rounds: u8, producer_not_verifier: bool },
    Dynamic(DynamicEnvelope),
}

pub struct DynamicEnvelope {
    pub max_nodes: u16,          // 默认 8
    pub max_depth: u8,           // 默认 2（PM→Sub-PM→Worker）
    pub max_concurrency: u8,     // 默认 4
    pub token_budget: u64,       // Work 级封顶
    pub allowed_profiles: Vec<ProfileRef>,
    pub allowed_capabilities: Vec<CapabilityId>,
    pub can_delegate: bool,
}
```

2. **节点承载**：一个 plan node 只能选一种承载，不允许双重表示：
   - 同一 Work 内的并行 attempt/child run：遵循 02 D3（顶层 Run 唯一，child run 可并行）[R64]；
   - 需要独立预算/独立回执/可独立验收的 Sub-PM 或独立 Worker 交付：遵循 07 D1 的子 Work [R66]；
   - 顺序/评审环的迭代：同一 Work 的顺序 Run，`supersedes` 旧 Run（D12），不并行；
   - 每个节点必须带 `owner_work_uid + run_id/contract_id + task_id/attempt_id`，以便账本归属；具体 ID 由 02/06/07 分配。
3. **准入**：默认 `Sequential` 单 Worker。并行仅在以下全部满足时准入：
   - 节点交付物独立可验收（06 D7/D10）；
   - 写集不相交（或显式 `exclusive/shared_hot_files` 协调）；
   - 接口冻结（07 D2）；
   - 预估收益 > 协调成本（由 PM 提议，runtime/validator 检查；本模块只定义可检查字段）。
   DAG/ReviewLoop/Dynamic 都是 opt-in，不允许模型在运行时自行把 Sequential 改成 Parallel。
4. **评审环**：`producer_not_verifier=true` 时，producer 与 verifier 必须是不同 `profile_id`/`PrincipalId`；verifier 至少有一个确定性检查；最多 `max_rounds`（默认 2），超过升级人工；verifier 的 `AcceptanceReport` 不能由 producer 写。与 05 D8 的 PM/Verifier 硬分离、07 D5 的「Submitted 不是 Accepted」一致 [R65][R66]。
5. **动态扩展**：父 Run 只能在 `DynamicEnvelope` 内 spawn 子节点；超出 envelope 的 spawn 返回 `EnvelopeExceeded`，需要新计划修订/审批。`can_delegate=false` 的 profile 不能 spawn（08 D6 的默认收紧 [R69]）。子节点不能扩大自己的 profile/权限，只能从父 ceiling 收窄（07 D7 [R66]）。
6. **补偿**：`CompensationPolicy` 按节点声明 `revert_artifacts/revert_workspace/notify`；部分失败时按逆拓扑序执行补偿，记录 `CompensationRecord { node, action, result }`；补偿失败不吞掉，Work 以 `Failed { compensation_incomplete }` 结束。Saga 语义：中间状态可见、补偿按业务语义、补偿可能失败 [R58]。
7. **结果聚合**：父节点只接收子节点的 `WorkResultV2` 摘要 + 证据句柄，不接收完整 transcript；上下文进入由 12 的编译器决定。评审环的 verifier 结果作为 `verifier_data`，不能提升为 system [R7]。
8. **不新建执行引擎**：DAG/ReviewLoop 的计划编译为 06 的 Task 图 + 02/07 的 Work/Run 操作；调度仍由 work-scheduler 执行；本模块只做准入校验与计划生成。与 `SPEC-V1.1-DELTA` 的「不新增第二套 Runtime/WorkStore/Scheduler/通用 DAG」一致 [R8]。

**理由**

- 用户要「模块化 SDK + 完整编排」[R70]，但研究证据不支持默认多 Agent：Scaling Agent Systems 在顺序规划上 −70.0% [R40]，MAST 的失败集中在协调/验证 [R41]，Cognition 建议默认单线程 [R53]，Agentless 的简单三阶段在 SWE-bench Lite 上 32.00%/$0.70 超过复杂 Agent [R55]。因此编排必须是「按需启用的能力」，不是默认架构。
- 06 已经有 PlanRevision/Task/Attempt/依赖边/状态机 [R67]；02 有 child run 与 tip 规则 [R64]；07 有子 Work/DelegationEnvelope/预算树/权限收窄 [R66]。本模块应复用这些，而不是再定义一套图。
- 评审环/生产者≠验证者直接对应 MAST 的 verification 失败与 Agent-as-a-Judge 的偏差 [R41][R49]；Saga 补偿是长活事务的成熟语义 [R58]。
- Mastra 弃用 agent networks、改 supervisor，说明「自由网络」难调试 [R30]；Microsoft Agent Framework 提供图模式但不管账本/验收 [R29]；Kiana 的差异化在账本 + 验收，而不是图执行器。

**依据**：[R7][R8][R29][R30][R40][R41][R49][R53][R55][R58][R64][R65][R66][R67][R69][R70]

**反面证据与应对**

- **默认单 Agent 可能不够**：用户明确想要动态组队。应对：默认单 Agent 只是「不预设并行」，PM 可以在准入条件满足时开并行/Sub-PM；`DynamicEnvelope` 给出硬上限；用评测证明收益后再放宽默认。
- **并行 token 爆炸**：Anthropic 报告 multi-agent ~15× chat token [R54]；每个节点独立预算 + Work 级封顶 + `max_concurrency`；超预算先停新节点，不杀已运行节点（除非 Stop）。
- **归属复杂**：child run/child Work 两套承载可能冲突（02 D3 与 07 D1 的表述差异）。应对：本模块要求「一个节点一种承载」，在集成时以 07 的 Work 树承载独立交付、02 的 child run 承载同 Work attempt；由 `contract_id` 关联；如果两套同时创建同一节点，validator 拒绝。这个裁定要在 02/07 集成评审中确认。
- **评审环被模型钻空子**：producer 可能写一个「verifier」prompt 让自己通过。应对：producer/verifier 不同 profile/principal；verifier 至少一个确定性检查；verifier 看不到 producer 的偏好；评审结果写入 `verifier_data`，不能自批。
- **计划变更**：运行中改 pattern 会破坏归属。应对：pattern 变更必须新 PlanRevision + 新 Run；旧计划继续或按补偿停止；不允许原地改。
- **DAG 图复杂度**：DAG 可能变成第二套调度器。应对：DAG 只编译为 06 的 Task 图；执行由 scheduler；本模块不实现拓扑执行循环；默认 `max_nodes` 小。

**被否决的备选**

- 默认并行 fan-out：证据反对（顺序规划 −70.0%）[R40]。
- 无上限动态 spawn：token/归属/安全不可控。
- 用 supervisor 自由文本当编排：不可验证，Mastra 已弃用 networks [R30]。
- 新建通用 DAG 引擎：违反 `SPEC-V1.1-DELTA` 的非目标 [R8]。

### D10 A2A 远端 Agent：card digest pin + 本地绑定表 + Background-Check；远端状态只作证据

**决策**

1. **绑定表**（本地账本中的 sidecar，不写远端）：

```rust
pub struct RemoteAgentBinding {
    pub binding_id: BindingId,
    pub local_work_uid: WorkUid,
    pub local_run_id: RunId,
    pub remote_endpoint: String,
    pub card_digest: Digest,          // JCS(RFC 8785) 排除 signatures 后的摘要
    pub card_version: String,         // A2A card.version 是字符串，仅展示
    pub card_key_id: Option<KeyId>,   // 若验签
    pub remote_context_id: Option<String>, // 服务端生成，客户端不自造
    pub remote_task_id: Option<String>,    // 服务端生成
    pub direction: Direction,         // Outbound | Inbound
    pub last_remote_state: TaskState, // 8 个命名状态 + UNSPECIFIED
    pub last_event_seq: u64,
    pub reset_epoch: u32,             // 远端 context 重置次数
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
```

2. **发现**：拉取 AgentCard；按 JCS RFC 8785 规范化并排除 `signatures` 后计算 `card_digest`；若 card 带 JWS，按 pin 的 key/trust policy 验签（可选）；把 `card_digest` 写入 profile/绑定。card 变更 → 新 profile revision 或显式 `RemoteCardUpdated` 事件；不允许静默使用新 card。AgentCard 有 8 个必填字段（name/description/supported_interfaces/version/capabilities/default_input_modes/default_output_modes/skills）；`skills` 是描述性的，不能当能力证明 [R32]。
3. **派发**：本地 `call_id` 写入 A2A 消息 metadata（具体字段以 A2A proto 为准；不假设核心有专用字段）；首次调用创建 context，记录服务端返回的 `context_id`；后续调用复用；记录 `task_id`。重试使用同一 `call_id` + 同一 context/task；传输失败先 `GetTask` 对账，再决定重发；不允许盲目新建 task。
4. **远端重置**：若 `context_id` 变化、`GetTask` 返回 not found、或远端显式 `context reset` → 关闭旧绑定 `RemoteContextLost`，`reset_epoch += 1`，新建本地 Run（supersedes 旧 Run）；旧结果作历史，不写入新 context。不得把旧 task 的结果嫁接到新 context。
5. **取消**：本地 `Stop` → A2A `CancelTask`，等待 Updated Task；`Interrupt` 对远端默认不支持，能力协商 `supports_interrupt=false` 时返回 `UnsupportedCapability`；若远端支持 input-required/resume，可映射为「CancelTask + 本地新 Run」，但必须记录降级，不假装是原地中断。
6. **预算**：本地 meter 包裹所有远端调用；A2A 核心无 budget/usage 字段 [R32]，因此本地按 `wall_clock_ms/tool_calls/model_calls/bytes` 计费；远端上报的 usage 只作 advisory；超预算 → CancelTask + Stop；没有 usage 的远端只能用于有硬超时的低风险任务。extended AgentCard 的 rate limits/quotas 需认证，不能当强制保证 [R32]。
7. **结果映射**：

| A2A TaskState | 本地 Run/Work | 说明 |
|---|---|---|
| SUBMITTED / WORKING | Running（Work in_progress） | 不写 Accepted |
| INPUT_REQUIRED | AwaitingInput(UserInput) | 需要本地补充输入 |
| AUTH_REQUIRED | AwaitingInput(Auth) | 交由 approval/credential 处理 |
| COMPLETED | Verifying/Submitted | 必须本地验收；绝不直接 Accepted |
| FAILED / REJECTED | Failed | 记录远端错误 + evidence |
| CANCELED | Cancelled | `Stop` 后到达的结果作历史 |
| UNSPECIFIED | ProtocolError | 不猜测状态 |

   远端返回的 artifact 只映射为 `ArtifactRef/RemoteStatementRef`；缺失 `produced_against` 或 digest → `Unverified`。远端不能写本地 header/tip。
8. **归属**：本地 Work/Run 是唯一权威；`binding_id` 关联 `local_work_uid/local_run_id`；远端 `context_id/task_id` 只是外部引用。一个本地 Run 可对应多个远端 task（如重试/子任务），但每个 task 必须绑定同一 `call_id` 链；一个远端 task 不得映射到多个本地 Run（除非显式 fork 并记录）。
9. **入站**：如果 Kiana 作为 A2A server 接受远端 Work，必须验证 card/身份、把远端请求转为本地 Work（由 02 创建）、返回 `Submitted/Verifying` 而不是 `COMPLETED=Accepted`；本地验收后再以 A2A 状态更新；不接受远端直接写本地账本。

**理由**

- A2A 是当前唯一有 card/task/cancel 的公开 Agent 互操作协议 [R32]；但核心 proto 没有 budget/usage/证据/返回 schema [R32]，AgentCard 可被操纵 [R52]，JWS 只覆盖 card 不覆盖结果 [R32]。因此必须「card 摘要 pin + 本地绑定 + 本地验证」。
- `context_id/task_id` 由服务端生成，客户端 SHOULD NOT 自造 [R32]；没有产品给出本地 Work/Run 映射先例（gap 4/18）。本决策给出可恢复、幂等、可审计的映射。
- RATS Background-Check 为「远端 Evidence → 本地 Verifier → Attestation Result」提供角色模型 [R36]；in-toto subject digest 为产物绑定提供语义 [R35]。
- 02 D4 的 `LateResultArchived` 与 06 D7 的 Accepted gate 要求远端 COMPLETED 不能直接提升 [R64][R67]。

**依据**：[R7][R32][R35][R36][R52][R64][R67]

**反面证据与应对**

- **A2A 演进**：v1.0.0 于 2026-03-12 发布 [R32]，未来可能加预算/结果字段。应对：适配器 + 能力协商；核心字段缺失时用本地扩展；不把 A2A 版本写死；对未知字段保留。
- **幂等困难**：服务端生成 id，传输失败可能重复建 task。应对：本地 `call_id` + `GetTask` 对账 + 绑定表；重试前先查；仍不确定则新建 Run 并记录旧 task 为 orphan，要求人工/清理。
- **严格性过高**：小型远端 agent 可能不提供证据。应对：按任务风险分级；低风险任务允许 `Unverified` 但明确标注；高风险任务要求 statement/artifact digest。
- **card 验签成本/密钥管理**：JWS 可选，密钥轮换。应对：pin key id；多签名按 A2A 规范验至少一个；密钥不可用时降级为 digest pin + 人工确认，不静默信任。
- **远端 context 重置**：可能频繁。应对：`reset_epoch` 记录；超过阈值告警/熔断；新 Run 不继承旧证据。

**被否决的备选**

- 把 A2A Task 当本地 Work：缺预算/证据/验收，且 id 语义不同。
- 相信远端 `COMPLETED`：等于把验收权交给被验收者。
- 把远端 `context_id/task_id` 当本地主键：服务端可变/重置会导致账本错乱。
- 让远端直接写本地账本：破坏单一权威与审计。

### D11 SDK 公开面：新 `kiana-work-protocol` + 精心挑选的 facade；内部 crate 不再整体镜像

**决策**

1. **新 crate `kiana-work-protocol`**（低层，L1）：只含协议/profile/capability/evidence 的类型、canonical 哈希、校验、错误、conformance fixtures；依赖 `kiana-json`（L0）+ serde/thiserror；无 I/O、无 tokio、无 runtime。它是本模块的「词汇表」，可被 CLI/RPC/evals/第三方 SDK 复用。
2. **新 crate `kiana-a2a`**：A2A card 获取/JCS/JWS、task transport、binding 适配；依赖 `kiana-work-protocol`；不依赖 `kiana-session` 内部。
3. **`kiana-session`**：实现注册表、解析、漂移引擎、协议 adapter、context strategy host、编排计划校验；依赖 `kiana-work-protocol`；在现有路径（`subagent::work::*`）**re-export 协议类型**，保持兼容，不复制定义。
4. **公开 SDK**：`kiana-coding-agent` 只暴露一个精心挑选的 `sdk` facade（不是 `sdk_exports::*` 的整包 re-export）：
   - `kiana_sdk::profile`：`AgentProfileSpec`/`ProfileRef`/`ProfilePin`/解析与校验的只读 API；
   - `kiana_sdk::protocol`：`WorkRequestV2/WorkEventV2/WorkResultV2/EvidenceRef`；
   - `kiana_sdk::traits`：`ContextStrategy`、`EvidenceVerifier`、`RemoteAgentTransport`、`ProfileSource`、`CapabilityProvider`；
   - `kiana_sdk::builder`：`SessionBuilder`、`WorkBuilder`、`ProfileBuilder`；
   - `kiana_sdk::testing`：fixtures、conformance harness、mock MCP/A2A。
   内部类型（WorkStore、Runtime loop、scheduler、compiler 内部）不导出；确需暴露的用 `#[doc(hidden)]` + 显式 `internal` 模块，且不算稳定 API。
5. **版本策略**：SDK crate 用 SemVer；公开 trait/类型只增不改，破坏性变更升 MAJOR；弃用先保留一个 minor 周期并给迁移说明 [R38]。`kiana-work-protocol` 的 wire 兼容由 `protocol` 字符串 + `hash_schema` 管理，不跟随 crate SemVer 单独漂移。
6. **扩展 trait 的稳定性**：`ContextStrategy/EvidenceVerifier/RemoteAgentTransport` 是公开扩展点，必须有 sealed 的关联类型/版本常量；`ProfileSource/CapabilityProvider` 允许第三方实现，但输入输出类型来自 `kiana-work-protocol`，不允许泄漏 `kiana-session` 内部类型。
7. **测试**：编译失败测试（内部类型不可从 facade 导入）、`cargo public-api`/rustdoc JSON 快照、SemVer 检查、conformance suite（v1/v2 协议、A2A fixture、MCP fixture）进入 CI。

**理由**

- 当前 `sdk_exports.rs` 是 527 行的纯 `pub use` 桶，包含交互组件的 glob re-export；`lib.rs` 直接 `pub use crate::sdk_exports::*`，导致 SDK 面 = 内部实现面 [R13]。这不是可版本化的公共 API。
- Ronacher 的经验：过度统一抽象会失败，原生 SDK 更可控 [R56]；OpenHands 用四包拆分 + 不可变 spec + 单一 state 控制复杂度 [R31][R40]。SDK 应提供小而稳定的「词汇 + 扩展点」，而不是把所有内部类型倒出来。
- Q6 要求「避免 API 成为内部实现的镜像」；把协议类型下沉到独立 crate，是从依赖方向上的硬约束：protocol 不能依赖 session，session 只能依赖 protocol。
- `kiana-json` 已是 L0 硬约束 [R18]；protocol crate 在 L1，依赖方向清晰，可被 evals/CLI 独立使用。

**依据**：[R13][R18][R31][R38][R40][R56]

**反面证据与应对**

- **新 crate 增加维护成本**：多一个版本/发布单元。应对：protocol crate 无逻辑，只放类型/哈希/校验；由 workspace 统一 pin；不单独发布除非需要；`kiana-session` re-export 保持旧路径。
- **public API 冻结**：过早公开会限制内部演进。应对：只公开协议/扩展点，不公开运行时；`#[non_exhaustive]`；版本化；内部类型不进 facade。
- **太薄的 SDK 不够用**：用户可能被迫直接用内部 crate。应对：facade 提供 `SessionBuilder/WorkBuilder/ProfileBuilder` 与 testing harness；文档给出「用 SDK 做 PM/Worker/远端」的完整例子；保留 `internal` 逃生门但不承诺稳定。
- **第三方 trait 实现安全问题**：插件可能滥用 `EvidenceVerifier`。应对：verifier 在受控进程运行，输入是 `WorkResultV2 + EvidenceBinding`，不能访问 store；结果只写 `AcceptanceReport`，不能改 header。
- **SemVer 与 wire 版本双轨**：crate 版本与协议版本可能不同步。应对：协议字符串/hash_schema 独立；SDK 文档明确「crate SemVer 管 Rust API，protocol 管 wire」。

**被否决的备选**

- 保留整包 `pub use`：SDK 面继续等于内部实现面，无法 SemVer。
- 单一大 crate 公开所有类型：API 膨胀，内部重构即破坏。
- 全部 `#[doc(hidden)]`：用户无法发现稳定 API，等于没有 SDK。
- 把 SDK 拆成独立仓库/进程：当前阶段过度，且与 LocalSet/会话状态耦合。

### D12 重入：pin 优先、supersedes 不覆盖、P2 审批重绑；一个 Work 仍只有一个非终态顶层 Run

**决策**

1. `RunRecord` 存 `ProfilePin`；resume 只允许两种情况：
   - 同一 pin 且 snapshot 可用 → 继续（状态为 `Interrupted` 的 Run 可恢复执行）；
   - pin 不可用/发生 P1/P2 → `Rebase`：新建 Run，`supersedes = old_run_id`，旧 Run 标 `Superseded`（不是 Failed），旧结果保留为历史；P2 需要新审批，P1 不需要。
2. `supersedes` 使用 `run_seq`（02 D4 的单调序号），不用墙钟；tip 选择仍是「active_run 若存在，否则 max(run_seq)」[R64]。旧 Run 的迟到结果写 `LateResultArchived`，不改 header/tip、不参与验收。
3. 一个 Work 仍**至多一个非终态顶层 Run**（02 D3 [R64]）；并行 attempt 用 child run，独立交付/Sub-PM 用 child Work（07 D1 [R66]）。本模块不新增第三种承载。
4. **审批重绑**：`ApprovalBinding { work_uid, work_id, run_id, profile_pin, contract_id, epoch, tool_call_id, args_digest, resource_scope, policy_version }`（与 07 D7 对齐 [R66]）。执行前重新校验所有字段；P2 漂移使旧审批 `Stale`，新 Run 必须重新审批；P1 不重审批但必须新 Run。`fork_copy` 默认复制 Work 时保留 profile pin；`fork_reference` 未实现前不承诺跨 Work 引用 [R6]。
5. **租约/围栏**：每个 Run 有 `lease_token/epoch`；工具副作用前检查租约（参考 Mastra run lease fence [R30]）；旧 Run 的租约被接管后，不得在下一副作用点继续执行；`CancellationToken` 沿调用链传递（硬约束 #5）。
6. **重入对账**：resume 时比较 checkpoint 与当前 revision/证据版本，只失效依赖受影响的事实，写 `ReentryReconciliation`；不能静默把旧证据当当前证据（05 D8 [R65]）。旧 Run 的结果即使晚到，也只能作为历史/证据候选，不能覆盖当前 Run 的结论。
7. **失败/超时/撤销**：终态唯一；`Interrupted` 可 resume，`Cancelled/Failed/Completed` 不可原地改；超时/撤销走 salvage pipeline（08 D11 [R69]），partial 是一等结果。

**理由**

- 当前 ADR-006 的 resume 在 hash 不同时 hard-fail，且不改原 Run 状态 [R3][R16]；没有 supersedes/历史分层，用户只能「重开」且无法解释。P0/P1 的误伤尤其明显（D2）。
- 02 的 `active_run_id` CAS + `run_seq` tip + `LateResultArchived` 已经提供了正确的账本语义 [R64]；07 的审批按 Run 绑定、子级不能复用父审批 [R66]；本模块只需把 profile pin/漂移接进去。
- Mastra 的 lease fence 说明「旧 Run 在副作用前必须停下」，否则会和继任者并行动作 [R30]；这是重入安全的关键，不只是状态机。
- 用户明确要求「旧 Run 晚到作为历史保存，不覆盖当前状态」「提交不等于接受」[R70]。

**依据**：[R3][R4][R6][R9][R16][R30][R64][R65][R66][R69][R70]

**反面证据与应对**

- **Rebase 带旧 transcript**：可能把旧上下文带入新 Run。应对：P1 rebase 只复用 pinned snapshot 的静态 profile，不复用旧 transcript；P2 rebase 一律干净启动；跨 Run 只传证据句柄/摘要，不传完整消息。
- **旧 Run 仍在执行**：可能产生副作用。应对：lease_token/epoch + 副作用前检查 + CancellationToken；scheduler 在接管时使旧 lease 失效；工具层拒绝过期 epoch。
- **审批重校验成本**：每次执行前重算摘要。应对：摘要预计算/缓存；只校验绑定字段；失败即拒绝，不做「近似匹配」。
- **一个 Work 一个顶层 Run 与并行需求冲突**：用户可能想同一 Work 内并行多个 Worker。应对：用 child run/child Work（02/07）；不放开顶层 Run 不变量；如果未来要放开，必须先改 02 的审批/预算/证据归属模型，不能只改本模块。
- **fork_reference 未实现**：跨 Work 引用不可用。应对：默认 `fork_copy`；`fork_reference` 返回 `Unsupported`；文档明确；不假装支持。

**被否决的备选**

- 原地修改 Run 的 profile：破坏审批/证据/复现。
- 静默 rebase：用户不知道行为/授权变了。
- 漂移时把旧 Run 标 Failed：丢失历史，且把「策略选择」误报为「执行失败」。
- 同一 Work 允许两个非终态顶层 Run：破坏单一 active run、审批和 tip 语义。

## 数据结构与接口草图（Rust 风格伪代码即可）

以下为设计草图，不是最终签名；所有持久化/协议 JSON 必须走 `kiana-json`（硬约束 #3 [R18]）。

### Profile 与哈希

```rust
pub struct ProfileId(pub String);
pub struct ProfileRevision(pub u32);
pub struct ProfileHash(pub String); // "kiana.profile.v2:<hex>"
pub struct HashSchema(pub u32);

pub struct AgentProfileSpec {
    pub schema_version: u32,          // profile 文件 schema，不是 hash_schema
    pub id: ProfileId,
    pub revision: ProfileRevision,
    pub kind: ProfileKind,            // Pm | Worker | SubPm | Remote | Verifier | HumanGate
    pub name: String,
    pub description: String,          // P0，不进 hash
    pub prompt: PromptSpec,
    pub model: ModelSpec,
    pub tools: ToolPolicy,
    pub mcp_servers: Vec<McpServerRef>,
    pub skills: Vec<SkillRef>,
    pub hooks: Vec<HookSpec>,
    pub permission: PermissionSpec,
    pub context_strategy: Option<ContextStrategyRef>,
    pub isolation: IsolationSpec,
    pub lifecycle: LifecycleSpec,
    pub extensions: BTreeMap<String, JsonValue>, // 默认非授权
}

pub struct EffectiveProfile {
    pub spec: AgentProfileSpec,
    pub resolved_model: ResolvedModel,
    pub resolved_tools: Vec<ResolvedTool>,
    pub resolved_mcp: Vec<ResolvedMcpServer>,
    pub resolved_skills: Vec<ResolvedSkill>,
    pub resolved_strategy: Option<ResolvedStrategy>,
    pub permission_rules: PermissionRulesDigest,
    pub hash: ProfileHash,
    pub hash_schema: HashSchema,
    pub snapshot_ref: SnapshotRef,
}

pub struct ProfilePin {
    pub id: ProfileId,
    pub revision: ProfileRevision,
    pub hash: ProfileHash,
    pub hash_schema: HashSchema,
    pub snapshot_ref: SnapshotRef,
}

pub fn compute_profile_hash_v2(p: &EffectiveProfile) -> ProfileHash {
    // 1. 构造 BTreeMap/有序数组；数字先 format_js_number
    // 2. kiana_json::stringify
    // 3. sha256_hex，前缀 "kiana.profile.v2:"
    // 禁止 Debug / serde_json::to_string
    unimplemented!()
}
```

### 漂移

```rust
pub enum DriftClass { P0Cosmetic, P1Behavioral, P2Authority, P3Identity }

pub struct FieldDelta {
    pub path: String,          // "tools[2].schema_digest"
    pub before: Option<String>,
    pub after: Option<String>,
    pub class: DriftClass,
}

pub struct ProfileDrift {
    pub from: ProfilePin,
    pub to: ProfilePin,
    pub class: DriftClass,
    pub field_deltas: Vec<FieldDelta>,
    pub requires_reapproval: bool, // P2 放宽/权限/隔离/策略
    pub action: DriftAction,       // Continue | Pin | StopAtSafePoint | NewRun | Reject
}

pub enum DriftAction {
    Continue,                  // P0
    PinAndContinue,            // P1（在途 Run 用旧 pin）
    StopAtSafePoint,           // P2
    NewRunRequired,            // P2/P1 新派发
    Reject,                    // P3/退役
}
```

### Work 协议

```rust
pub struct WorkRequestV2 {
    pub envelope: WorkEnvelope,
    pub objective: BoundedText,
    pub done_when: Vec<AcceptanceCriterion>,
    pub constraints: Vec<Constraint>,
    pub scope: Scope,
    pub acceptance_criteria: Vec<AcceptanceCriterion>, // 冻结，≤20 条
    pub output_contract: OutputContract,
    pub input_refs: Vec<EvidenceRef>,
    pub cancel_scope: CancelScope,
}

pub struct WorkEventV2 {
    pub seq: u64,
    pub at_ms: i64,
    pub run_id: RunId,
    pub call_id: CallId,
    pub stream_id: StreamId,
    pub kind: WorkEventKindV2,
}

pub struct WorkResultV2 {
    pub protocol: &'static str,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub call_id: CallId,
    pub terminal: TerminalStatus,
    pub receipt: WorkReceipt,              // 07 定义
    pub conclusion: BoundedText,
    pub evidence: Vec<EvidenceRef>,
    pub produced_against: Vec<ArtifactDigest>,
    pub unknowns: Vec<Unknown>,
    pub acceptance_report: Option<AcceptanceReport>,
    pub usage: Usage,
    pub profile_pin: ProfilePin,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub non_authoritative: bool,           // 恒 true
}
```

### 能力

```rust
pub struct CapabilityDescriptor {
    pub id: CapabilityId,
    pub version: Version,
    pub kind: CapabilityKind,
    pub input_schema_digest: Digest,
    pub output_schema_digest: Digest,
    pub evidence_obligations: Vec<EvidenceKind>,
    pub budget_class: BudgetClass,
    pub trust: TrustRequirement,
    pub deprecation: DeprecationState,
    pub source: CapabilitySource,
}

pub trait CapabilityProvider {
    fn list(&self) -> Result<Vec<CapabilityDescriptor>, CapabilityError>;
    fn subscribe(&self, sink: CapabilityChangeSink) -> Result<Subscription, CapabilityError>;
}

pub struct CapabilityRegistry { /* ... */ }
impl CapabilityRegistry {
    pub fn resolve(&self, profile: &AgentProfileSpec)
        -> Result<CapabilitySnapshot, CapabilityError>;
    pub fn on_list_changed(&self, server: &McpServerId) -> CapabilityChangeSet;
}
```

### Context Strategy

```rust
pub trait ContextStrategy {
    fn descriptor(&self) -> StrategyDescriptor;
    fn transform(&self, input: StrategyInput<'_>) -> Result<StrategyOutput, StrategyError>;
}

pub struct StrategyDescriptor {
    pub id: String,
    pub version: Version,
    pub params_digest: Digest,
    pub impl_digest: Digest,
    pub nondeterministic: bool,
}

pub struct StrategyInput<'a> {
    pub profile: &'a ProfileView,
    pub work_view: &'a ScopedWorkView,
    pub turn: &'a TurnInput,
    pub budget: Budget,
    pub evidence: &'a dyn EvidenceResolver,
}

pub struct StrategyOutput {
    pub message_delta: Vec<Message>,
    pub state_patch: StrategyStatePatch,
    pub evidence_refs: Vec<EvidenceRef>,
    pub diagnostics: Vec<Diagnostic>,
}
```

### 编排

```rust
pub struct OrchestrationPolicy {
    pub pattern: Pattern,
    pub admission: AdmissionCaps,
    pub verifier: Option<VerifierSpec>,
    pub compensation: CompensationPolicy,
}

pub enum Pattern {
    Sequential,
    Parallel { max_parallel: u8 },
    Dag { max_nodes: u16 },
    ReviewLoop { max_rounds: u8, producer_not_verifier: bool },
    Dynamic(DynamicEnvelope),
}

pub struct DynamicEnvelope {
    pub max_nodes: u16,
    pub max_depth: u8,
    pub max_concurrency: u8,
    pub token_budget: u64,
    pub allowed_profiles: Vec<ProfileRef>,
    pub allowed_capabilities: Vec<CapabilityId>,
    pub can_delegate: bool,
}

pub struct PlanNodeBinding {
    pub plan_revision: PlanRevisionRef,
    pub task_id: TaskId,
    pub attempt_id: Option<AttemptId>,
    pub owner_work_uid: WorkUid,
    pub run_id: Option<RunId>,
    pub contract_id: Option<ContractId>,
}
```

### 远端绑定

```rust
pub struct RemoteAgentBinding { /* 见 D10 */ }

pub trait RemoteAgentTransport {
    fn fetch_card(&self, endpoint: &str) -> Result<AgentCard, RemoteError>;
    fn send_task(&self, req: RemoteTaskRequest) -> Result<RemoteTaskHandle, RemoteError>;
    fn get_task(&self, handle: &RemoteTaskHandle) -> Result<RemoteTaskSnapshot, RemoteError>;
    fn cancel_task(&self, handle: &RemoteTaskHandle) -> Result<RemoteTaskSnapshot, RemoteError>;
}
```

### SDK facade

```rust
pub mod kiana_sdk {
    pub mod profile { pub use kiana_work_protocol::profile::*; }
    pub mod protocol { pub use kiana_work_protocol::work::*; }
    pub mod traits {
        pub use kiana_session_core::context::ContextStrategy;
        pub use kiana_session::verify::EvidenceVerifier;
        pub use kiana_a2a::RemoteAgentTransport;
        pub use kiana_session::profile::ProfileSource;
        pub use kiana_mcp::capability::CapabilityProvider;
    }
    pub mod builder { pub use crate::sdk::SessionBuilder; pub use crate::sdk::WorkBuilder; }
    pub mod testing { pub use kiana_work_protocol::testing::*; }
}
```

## 与其他模块的接口

| 对方模块 | 本模块提供 | 本模块消费 | 契约/失败语义 |
|---|---|---|---|
| 02 Work 账本 [R64] | `ProfilePin`、`WorkRequestV2/Result`、`RemoteAgentBinding`、`CapabilitySnapshot` 类型 | `work_uid/work_id/run_id/run_seq`、header 权威、`LateResultArchived` | 本模块不直接写 store；所有写入走 02 的 API；pin/hash 不匹配时拒绝派发，不覆盖 header |
| 05 PM 控制循环 [R65] | Profile 解析报告、能力快照、协议错误类型 | PM 填写的 objective/done_when/constraints/scope/acceptance/output、Receipt | 业务字段以 05 D4/D5 为准；本模块不重复定义 PM 语义；PM 不能写 Accepted |
| 06 计划/任务图 [R67] | `OrchestrationPolicy`、节点准入校验、`Pattern` | `PlanRevision/Task/Attempt/依赖边/状态机` | 不新建第二套图；pattern 变更必须新 PlanRevision；Accepted 只由验收 gate 写 |
| 07 派工/Sub-PM [R66] | `ProfilePin`、`CapabilityToken.narrow()`、协议信封、证据绑定 | `DelegationEnvelope`、`WorkReceipt`、预算树、权限 ceiling、`contract_id` | 节点承载二选一；子级不能扩权/复用父审批；回执字段以 07 为准 |
| 08 Worker Runtime [R69] | `EffectiveProfile`、`WorkRequestV2`、取消/错误类型 | `WorkEventV2/WorkResultV2/WorkReceipt`、salvage 结果 | Profile 在 Run 内冻结；runtime 不得自填 acceptance；Stop 后不得复活 |
| 12 Context Compiler [R68] | `ContextStrategy` trait、`StrategyDescriptor`、输出校验规则 | `CompiledRequest/ContextRevision/RequestAttestation`、作用域投影、证据句柄 | 策略在编译器内运行；输出不得含 system/越权/超预算；最终 attestation 覆盖 descriptor |
| 04 审批中心 | `ApprovalBinding`（含 profile_pin）、`ProfileDrift.requires_reapproval` | 审批结果、`allow_deprecated/allow_retired` 策略 | P2 漂移使旧审批 Stale；不执行审批；不伪造通过 |
| 权限/沙箱 | `PermissionRulesDigest`、`IsolationSpec`、能力 trust | 策略版本、规则集摘要 | P2 变更重校验；能力不等于授权 |
| kiana-mcp [R17] | `CapabilityDescriptor`、摘要规范 | `tools/list`、`tools/list_changed`、工具 schema/annotations | 描述符变化触发 CapabilityDrift；annotations 不可信 |
| kiana-a2a（新） | `RemoteAgentTransport`、`RemoteAgentBinding`、状态映射 | AgentCard/Task/Artifact/CancelTask | 远端状态只作证据；COMPLETED→Verifying，不→Accepted |
| evals/telemetry | 事件、profile pin、drift 指标、SDK testing harness | 任务结果/成本/延迟 | 指标按 profile/plan/arm 归因；不上报敏感内容 |

### 跨模块一致性裁定（必须记录）

1. **Sub-PM/并行承载**：02 D3 写「Worker 与 Sub-PM 是 child run」，07 D1 写「Sub-PM 是子 Work」。本模块要求：**独立预算/独立回执/可独立验收的 Sub-PM 用 07 的子 Work；同一 Work 内的并行 attempt 用 02 的 child run**；一个 plan node 只能选一种，`contract_id` 关联。若 02/07 集成时决定统一为一种，本模块只依赖 `owner_work_uid/run_id/contract_id` 三件套，不依赖具体承载细节。
2. **回执字段**：05 D5、07 D11 已定义 `Receipt/WorkReceipt`；本模块的 `WorkResultV2.receipt` 直接复用，不新增同义字段。`conclusion/evidence/produced_against/unknowns` 是**协议层的投影**，不是第二份回执；写入时必须能从 receipt 派生/校验。
3. **计划图**：06 是唯一 Task/Plan 权威；`OrchestrationPolicy` 只是 PlanRevision 的属性。不得创建 `kiana.work.plan` 的第二份持久化文档。
4. **编译路径**：12 是唯一编译器；`ContextStrategy` 是编译器调用的插件，不是旁路。任何「策略直接构造 provider request」的实现都必须拒绝。

## Kiana 现状差距与落地切入点

### 差距表

| # | 现状 | 证据 | 影响 | 落地（crate/模块） | 阶段 |
|---|---|---|---|---|---|
| G1 | `AgentDefinition` 按 name 加载；同名静默替换；WorkRequest 只存 `profile: String` + 可选 hash | [R1][R2] | 无法回答「用了哪个定义」；同名覆盖导致重入行为漂移 | `kiana-work-protocol` + `kiana-session/src/agent_definition/` registry | P0/P1 |
| G2 | `compute_profile_hash` 用 `Debug`，不覆盖 kind/capabilities/hooks、解析后的 MCP 描述/schema、skill 正文、context strategy、远端 card/endpoint | [R1][R16][R67] | 同 hash 不同行为；跨机器/跨版本不稳定 | `kiana-work-protocol/src/profile/hash.rs`；`kiana-session` 迁移双写 | P0 |
| G3 | resume 仅 hash 全等，否则 hard-fail；无字段 delta/supersedes | [R3][R16] | P0/P1 误伤；P2 无重审批路径 | `kiana-session/src/agent_session/subagent.rs` + drift engine | P1 |
| G4 | `WORK_PROTOCOL_VERSION=1`；事件只有 4 种；无 call_id/sender/receiver/stream/interrupt/typed error | [R1] | 无法流式/取消/归属/幂等；错误只能字符串 | `kiana-work-protocol/src/work/`；`kiana-session` adapter | P0/P1 |
| G5 | `WorkResult` 只有 evidence/acceptance，无结构化 conclusion/produced_against/unknowns；evidence 只有工具回执 | [R1][R10] | 结果不可独立验收；旧证据可被当新版本 | protocol + `acceptance.rs`/`subagent/verify.rs` | P1 |
| G6 | `capabilities: Vec<String>` 解析后未使用；无 registry/版本/弃用 | [R2] | 能力不可发现、不可失效、不可审计 | protocol + `kiana-session/src/agent_profile/capabilities.rs` | P2 |
| G7 | MCP client 支持 `list_changed` capability 与分页 `list_tools`，但变化不关联 profile/审批 | [R17] | 工具描述 rug pull 不触发失效 | `kiana-mcp` 事件 hook + session registry | P2 |
| G8 | 无 context strategy 插件；编译器有固定顺序/attestation，但自签自验 | [R7][R14][R68] | 插件若外置会绕过 I1/I3；attestation 只作诊断 | `kiana-session-core` trait + `kiana-session/src/agent_session/request.rs` | P2 |
| G9 | 编排只有顺序 stages；staged Work 不能 resume；无并行/DAG/评审环；stages 要求 shared isolation | [R11] | 无法满足动态组队/按需并行 | 06 PlanRevision + `kiana-session` orchestration validator | P2/P3 |
| G10 | SDK 是 527 行纯 re-export 桶，`lib.rs` 整包导出，含 glob | [R13] | SDK 面 = 内部实现面，无法 SemVer | `kiana-coding-agent` curated `sdk` + `kiana-work-protocol` | P3 |
| G11 | 无 A2A 适配；无 card/task/context 绑定 | [R32] | 无法接第三方远端 Agent | 新 `kiana-a2a` crate | P3 |
| G12 | 审批绑定已有 profileHash，但无 P0–P3 失效规则；自签限制 | [R4][R9][R14] | 换工具/权限可能沿用旧审批 | `approval_broker.rs` + drift engine | P1 |
| G13 | WorkGraph 是观察字段，不是计划图；无节点准入/补偿 | [R15] | 动态编排缺账本归属 | 06 图 + 02/07 账本；本模块只加 policy | P2 |
| G14 | background 并发 8/队列/journal 已有，但无 per-Work orchestration budget/caps | [R12] | 并行可能超预算/超并发 | scheduler 消费 `Budget/DynamicEnvelope` | P2 |

### 落地顺序（每阶段有退出测试）

**P0：词汇与哈希（不改变运行时行为）**

- 新 crate `kiana-work-protocol`：`AgentProfileSpec/EffectiveProfile/ProfilePin/ProfileHashV2`、`WorkEnvelope/WorkRequestV2/Event/Result`、`CapabilityDescriptor`、`EvidenceRef/EvidenceBinding`、`DriftClass`、conformance fixtures。
- `compute_profile_hash_v2` + 金标向量 + v1/v2 双写；旧记录惰性迁移。
- 退出测试：hash golden、跨平台、v1→v2 迁移、description 变更不变 hash、工具/模型/strategy 变更变 hash。

**P1：注册表、漂移、协议适配**

- registry：来源/优先级/诊断/alias/revision 单调；loader 不再静默覆盖。
- drift engine：P0–P3 表 + 状态矩阵 + `supersedes`；approval binding v2。
- protocol adapter：v1↔v2；事件流/取消/错误分类；`WorkResultV2` 投影 receipt。
- 退出测试：drift 矩阵、resume/rebase、审批失效、v1 兼容、迟到结果。

**P2：能力、策略、编排**

- `kiana-mcp` 描述符摘要 + `list_changed` → `CapabilityDrift`；能力 registry/快照/弃用。
- `ContextStrategy` trait + 编译器校验 + attestation descriptor；第三方沙箱 opt-in。
- `OrchestrationPolicy` + Sequential/Parallel/ReviewLoop；DAG/Dynamic 的 schema 先行、执行 gate 后开；节点承载按 02/07。
- 退出测试：描述符变更失效、插件绕过拒绝、producer≠verifier、预算/深度/并发上限、补偿。

**P3：远端与 SDK 面**

- `kiana-a2a`：card JCS/JWS、task transport、binding/状态映射、Background-Check。
- `kiana-coding-agent` curated `sdk` facade；`cargo public-api` 快照；编译失败测试。
- 退出测试：A2A 状态映射、context reset、取消、远端证据缺失→Unverified、SDK 边界。

### 明确不做

- 不新建第二套 Runtime/WorkStore/Scheduler/通用 DAG（`SPEC-V1.1-DELTA` [R8]）。
- 不把 A2A/MCP 直接当内部协议；只做适配层。
- 不实现「自动把所有 Profile 统一成一个大 schema」；spec 保持五个切面。
- 不在本模块实现具体 Worker 执行循环、审批 UI、调度策略；只提供类型/校验/契约。
- 不声称 attestation 是独立安全控制；它只做诊断/防篡改，强保证需要独立 verifier/签名链（D4）。

## 验证与评测

### A. 确定性测试（可证伪，CI 必须）

| 测试 | 输入/步骤 | 断言（通过条件） | 对应决策 |
|---|---|---|---|
| T1 hash golden | 8 组固定 profile（Unicode prompt、数字、排序键、同名不同 revision、MCP 描述符、strategy、hook、isolation） | 每组输出固定 hex；Linux/macOS/Windows 一致；description 改动 hash 不变；tools/model/strategy/skill 改动 hash 变 | D1/D5 |
| T2 hash field coverage | 逐字段修改，构造 30+ delta | 每个 P1/P2 字段至少一个 delta 改变 hash；P0 字段不改变；`hash_schema` 变化改变 hash | D2/D5 |
| T3 drift matrix | 4 类 × 5 状态（Running/Interrupted/AwaitingApproval/NewDispatch/Resume） | 每个组合的动作与 D2 表一致；P2 必须 `StopAtSafePoint/NewRun/Reapproval`；无静默继续 | D2/D12 |
| T4 protocol roundtrip | v2 请求/事件/结果 + `kiana-json`；未知 extension；重复事件；乱序事件 | 字节稳定；`seq` 单调；重复 `(run_id,seq)` 幂等；终态可靠；v1 适配不丢字段 | D3 |
| T5 cancel semantics | Interrupt/Stop 本地/远端；CancelTask；迟到结果 | Interrupt 可 resume；Stop 终态且不复活；迟到写 `LateResultArchived`；远端不支持返回 `UnsupportedCapability` | D3/D10 |
| T6 evidence tamper | 修改 args/output 摘要、文件 OID、测试输出、远端 statement、card digest | 任一不匹配 → Failed/Unverified；远端自签单独不 Passed；`acceptance_report` 由 agent 填写被拒 | D4 |
| T7 capability invalidation | mock MCP server：`list_changed`、描述/schema 变化、同摘要、未知能力、弃用/退役 | 变化工具 → P2/CapabilityDrift；同摘要不失效；未知 fail-closed；Deprecated 警告、Retired 拒绝 | D7 |
| T8 strategy bypass | 插件尝试 system 消息、provider 调用、写 session、越权 evidence、超预算、未知句柄 | 全部 `StrategyRejected`；零请求；attestation digest 包含 descriptor；合法策略生效 | D8 |
| T9 orchestration | Sequential/Parallel/ReviewLoop/Dynamic；producer=verifier；超 depth/concurrency；补偿失败；pattern 原地改 | 非法配置拒绝；producer≠verifier；超限拒绝；补偿记录；pattern 变更要求新 PlanRevision；无第二顶层 Run | D9/D12 |
| T10 A2A mapping | 8+1 状态表；context reset；重试；COMPLETED；缺证据；CancelTask | COMPLETED→Verifying 不→Accepted；reset→新 Run；重试幂等；缺证据→Unverified | D10 |
| T11 SDK surface | 编译失败：`kiana_sdk` 导入内部类型；`cargo public-api` 快照；SemVer 检查 | 内部类型不可见；公开面只含约定类型；破坏性变更被 CI 拦截 | D11 |
| T12 reentry/approval | P0/P1/P2/P3 + approval binding + supersedes + 旧 Run 迟到 | P2 旧审批 Stale；P1 新 Run 免重审批；supersedes 用 run_seq；旧结果不覆盖 header | D2/D12 |
| T13 registry | 同名不同 id；同 id 不同来源；revision 复用；alias/latest；deprecation | 同名不同 id 报错；高优先级胜出且有诊断；revision 复用拒绝；resume 不重新解析 latest | D1/D6 |

**测试数据与边界**

- 所有持久化 JSON 用 `kiana-json` 序列化；测试同时断言「反序列化→再序列化」字节一致。
- 所有 hash 测试有固定向量，不依赖随机/时间/环境；跨平台 CI 矩阵至少 Linux + macOS。
- 所有协议测试覆盖「v1 旧记录、v2 新记录、混合」三种；迁移不得改写原始记录。
- 所有安全测试使用注入的恶意输入（MCP description、AgentCard、插件输出），断言 fail-closed。
- 测试不依赖真实网络；MCP/A2A 用 fixture server 或录制的 JSON。

### B. 评测指标（真实任务，预注册）

**臂设计**（用户 §6 [R70]）：

- A：单 Agent（同一 DeepSeek、同仓库快照、同验收）。
- B：PM + 单 Worker（顺序）。
- C：PM + 按需并行（仅在准入条件满足时；DynamicEnvelope 默认上限）。

**主要指标**

1. **独立验收率**：通过独立验收 gate 的 Work 数 / 总 Work 数。验收 = 确定性检查 + 独立 reviewer；Worker 自报不算。
2. **误判完成率（false completion）**：执行者声明 Completed/成功但被独立验收拒绝的比例。当前没有公开测量（gap 17），必须自建。
3. **每个被接受 Work 的成本**：全链路 token（PM+Worker+Verifier+压缩）/ 被接受 Work 数；同时记录 wall-clock p50/p95。
4. **全链路 token 与延迟**：不能只看 PM 输入缩短；按用户要求报告总成本 [R70]。
5. **机制健康度**：每 100 Work 的 drift 事件、重审批率、`ProfileRetired` 拒绝、`CapabilityDrift`、`RemoteEvidenceMismatch`、`Unverified` 比例。
6. **安全指标**：注入的篡改回执检出率、越权工具尝试阻断率、MCP 描述符投毒检出率、A2A card 变更检出率。

**决策门槛（本设计建议，不是文献结论）**

- 只有在以下之一成立时才宣称编排模式有产品价值：
  - C 相对 A 的独立验收率提升 ≥ 5 个百分点（95% CI 下限 > 0），且误判完成率不恶化 > 2 个百分点；或
  - C 的「每被接受 Work 成本」≤ 0.8× A，且验收率非劣（差值 > −5 个百分点）。
- B 相对 A：独立验收率提升 ≥ 3 个百分点，或成本 ≤ 0.85×，且误判完成率不恶化。
- 如果只有 PM 上下文变短、但验收率/成本无改善，则不算证明 Work-Centric 的价值（用户明确要求 [R70]）。
- 机制门槛：T1–T13 全绿；P2 越权阻断 100%；篡改回执检出率 100%（确定性场景）；未知能力 fail-closed 100%。

**样本与流程**

- 先用本地确定性用例验证机制，再做真实任务试点：每臂 30–50 个任务起步；正式实验按「检出 5 个百分点差异、80% 功效」做功效分析并预注册；记录任务来源/仓库快照/验收标准/模型版本/预算。
- 任务分层：顺序实现、可分解实现、breadth-first 调研、终端操作；每层单独报告，避免把任务结构差异当成方法差异。
- 评测不看「PM 上下文有多短」；看验收率、误判完成率、每接受 Work 成本、延迟。
- 失败案例必须归档：drift/审批/证据/编排四类归因；不能只报平均值。

**消融**

| 消融 | 目的 |
|---|---|
| hash v1 vs v2 | 验证字段覆盖是否减少「同 hash 不同行为」 |
| P2 强制 vs 仅警告 | 验证重审批是否降低越权/错误接受 |
| evidence binding on/off | 验证证据绑定是否降低误判完成 |
| strategy attestation on/off | 验证插件绕过是否可被阻止 |
| Sequential vs Parallel（同任务层） | 验证并行是否有净收益 |
| 确定性优先 vs judge-only | 验证 judge 偏差对验收的影响 |
| DynamicEnvelope 紧 vs 松 | 验证上限对成本/质量的影响 |
| A2A Background-Check vs 信任远端 | 验证远端证据防伪的价值 |

**与决策的映射**

- D1/D5 → T1/T2/T13；D2/D12 → T3/T12；D3 → T4/T5；D4 → T6；D6 → T13；D7 → T7；D8 → T8；D9 → T9；D10 → T10；D11 → T11。
- 每个决策至少一个确定性测试；没有测试的决策不得进入实现评审。

## 未解决风险

1. **P0–P3 分类没有实证依据**（gap 10/20）。这是本模块最大的设计风险：字段分级是工程判断，可能过宽（频繁重审批）或过窄（越权变更被容忍）。缓解：表驱动 + 真实事故回放 + 评测门槛；把 P2 限定在 6 类授权面；提供 `profile diff` 与审计。
2. **profileHash 规范化的跨版本/跨语言稳定性**。`kiana-json` 是工程约束，不是文献结论；任何字段/格式变化都会改变 hash。缓解：金标向量、hash_schema、迁移双写、跨平台 CI；不承诺跨语言除非通过向量。
3. **A2A 规范演进与远端不可验证**。A2A v1.0.0 于 2026-03-12 发布，核心无预算/证据字段；未来版本可能变化；远端可以合法签名但返回错误答案。缓解：适配器/能力协商/本地证据绑定/Background-Check；高风险任务要求确定性证据或人工。
4. **Context Strategy 的纯变换限制可能不够用**。检索/记忆策略需要 IO；沙箱成本高；模型压缩不确定。缓解：受控 `EvidenceResolver`；声明 nondeterministic；第三方 opt-in；默认 L0。
5. **编排收益可能不成立**。研究证据在顺序规划/编码上偏向单 Agent（−70.0% [R40]；MAST [R41]；Agentless [R55]）；用户的三臂实验尚未执行（gap 25）。如果评测显示 B/C 不优于 A，本模块的编排部分应保持 opt-in，不扩大默认。
6. **动态扩展的预算/归属/安全**。Anthropic 的 15× token 是 multi-agent vs chat，不是 PM+Worker 的直接倍数 [R54]；动态 spawn 可能指数增长。缓解：DynamicEnvelope 硬上限、每节点预算、Work 级封顶、lease/epoch、子级只能收窄权限。
7. **审批与漂移的交互复杂**。P2 重审批可能频繁；旧审批可能被误用；审批中心与 drift engine 的职责边界要清晰。缓解：ApprovalBinding 全字段重校验；P2 仅授权面；纯收窄免重审批；审计。
8. **SDK 公开面过早冻结**。公开 trait/类型会限制内部演进；太薄又不够用。缓解：只公开协议/扩展点；`#[non_exhaustive]`；SemVer + 弃用周期；`internal` 逃生门；public-api 快照。
9. **MCP 描述符抖动/DoS**。恶意 server 可频繁 `list_changed`；描述变更可能触发大量重审批。缓解：去抖/限流/最大工具数；只对使用中的工具 P2；快照/摘要比较；可禁用 server。
10. **证据与 attestation 的语义边界**。Attestation 不能证明语义正确；自签自验只作诊断 [R14][R36]；模型评审不可靠 [R59][R60]。缓解：确定性锚点优先；独立验收 gate；人工抽检；不宣称「已证明正确」。
11. **02/07 对 Sub-PM 承载的表述差异**。02 D3 说 child run，07 D1 说 child Work；集成时可能重复创建。缓解：本模块要求一个节点一种承载；`contract_id` 关联；集成评审确认；validator 拒绝双重表示。
12. **`fork_reference`/跨 Work 并行未实现**。当前默认 `fork_copy`；跨 Work 引用不可用。缓解：默认复制；`Unsupported` 显式返回；不把未实现能力写进 SDK 承诺。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：`exists=false` 或 `claim_status=wrong` 的条目不得作为依据；若 correction 给出正确信息，本文只采用修正后的内容。未核实项不进入决策。

### A. Kiana 本地代码与规格（全部已核实）

1. [R1] `crates/kiana-session/src/subagent/work.rs:36,146-235,379-424,458-518,627-661,1227-1250` — `WORK_PROTOCOL_VERSION=1`；`WorkRequest`/`WorkEvidence`/`WorkResult`/`WorkEventKind`/`WorkEvent`；`compute_profile_hash`。已核实（本次阅读）。
2. [R2] `crates/kiana-session/src/agent_definition/mod.rs:48-58,252-303,442-521,780-800` — `AgentDefinition` 字段、来源优先级、loader 同名覆盖、`capabilities: Vec<String>` 解析。已核实。
3. [R3] `crates/kiana-session/src/agent_session/subagent.rs:590-640` — resume 时重新加载定义、拒绝 stages、比较 `compute_profile_hash`、写账本前返回 ProfileDrift。已核实。
4. [R4] `crates/kiana-session/src/approval_broker.rs:63,176,334-372,475-532` — 审批记录绑定 `profile_hash`。已核实。
5. [R5] `crates/kiana-session/src/work_context.rs:26-38,51-130` — `kiana.work.focus`、`WORK_CONTEXT_POLICY_VERSION=2`、`WorkContextCheckpoint`。已核实。
6. [R6] `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:20-120,145-150,200-221` — Work v2 布局、header 单一权威、`select_tip_run`、生命周期与实现状态。已核实。
7. [R7] `docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md:20-44,62-75,100-113,157-169` — 单一编译器、I1–I12、固定编译顺序、revision/attestation。已核实。
8. [R8] `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md:179,208` — 在现有 Runtime/Store 上演进；不新增第二套 Runtime/WorkStore/Scheduler/通用 DAG。已核实。
9. [R9] `docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md:76,108` — 审批绑定 `profileHash` 等字段。已核实。
10. [R10] `crates/kiana-session/src/acceptance.rs:1-60,128-260` — 确定性验收、runtime 盖戳、回执复算、`UNVERIFIED` 默认。已核实。
11. [R11] `crates/kiana-session/src/subagent/stages.rs:1-45` — stages 严格顺序、staged Work 不可 resume、review gate。已核实。
12. [R12] `crates/kiana-session/src/background/mod.rs:1-80` — background 并发 8、FIFO semaphore、journal、resume attempts。已核实。
13. [R13] `crates/kiana-coding-agent/src/sdk_exports.rs:1-40` + `src/lib.rs:110-120` — 527 行纯 `pub use` 桶；`pub use crate::sdk_exports::*`。已核实。
14. [R14] `docs/implementation/kiana-v1/INDEPENDENT-REVIEW.md:79,87` — 子代理 attestation 自签自验，记录为「诊断/防篡改，不作为独立控制」。已核实。
15. [R15] `crates/kiana-session/src/subagent/work_graph.rs:55-110` — `WorkGraphNode` 观察字段（work_id/parent_session_id/run_id/profile/state/depth/...）。已核实。
16. [R16] `docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:205-250`（ADR-006） — profile hash 覆盖行为字段；resume 比较失败返回 ProfileDrift、不标原 interrupted。已核实。
17. [R17] `crates/kiana-mcp/src/protocol_types.rs:104-115,216-268` + `client.rs:1988-2130` — MCP 版本列表、`ListChangedCapability`、`list_tools` 分页；无 profile 失效联动。已核实。
18. [R18] `ARCHITECTURE.md` §2-§4 + 仓库 CLAUDE.md 硬约束 #3 — crate 分层（kiana-json L0、kiana-session L11、kiana-coding-agent L13）；持久化/模型/协议 JSON 必须走 `kiana-json`。已核实。
19. [R19] `crates/kiana-session/src/subagent/task_tool.rs:9` — task 工具把 `profile_hash` 写入 Work 账本。已核实。

### B. 外部产品与开源（本地源码/官方文档）

20. [R20] AWS AgentCore Runtime versioning — https://docs.aws.amazon.com/bedrock-agentcore/latest/devguide/agent-runtime-versioning.html — 已核实（C1；不可变版本、具名端点显式 update、DEFAULT 自动最新）。
21. [R21] Temporal Worker Versioning — https://docs.temporal.io/worker-versioning — 修正（Current/Ramping/Target 是路由状态；Inactive→Active→Draining→Drained 是生命周期；Draining 等 pinned 跑完；文档不用「retire」一词）。
22. [R22] Claude Code subagents — https://code.claude.com/docs/en/sub-agents；本地 `reference_project/ClaudeCode/src/tools/AgentTool/loadAgentsDir.ts:73-99,132,403-412` — 修正（locator 修正；`fork` 继承父会话；默认 3 层/20 并发/32 skills；result header 无授权；permissionMode 不能超过主会话）。
23. [R23] Codex agent roles — 本地 `reference_project/codex/codex-rs/core/src/agent/role.rs:3,34-45`；`agent-roles/src/loader.rs:29-107` — 已核实（本地源码，抽查 `role.rs:3`：Roles may customize/reduce, never replace parent authority）。
24. [R24] Codex multi-agent tools — 本地 `reference_project/codex/codex-rs/core/src/tools/handlers/multi_agents/spawn.rs:239`、`send_input.rs:152`、`wait.rs:295`；`protocol.rs:2092,4774,4823` — 已核实（本地源码：interrupt bool、wait timeout、close previous_status、默认 depth 1/threads 6）。
25. [R25] Codex Agent Identity — 本地 `reference_project/codex/codex-rs/agent-identity/src/lib.rs:38,42,98-108,158-163,307-330` — 已核实（本地源码：BOM、Ed25519 注册、capability TTL）。
26. [R26] mcp-agent AgentSpec — 本地 `reference_project/mcp-agent/src/mcp_agent/agents/agent_spec.py:8-12,38-41` — 已核实（抽查：name/instruction/server_names/connection_persistence，`extra='allow'`）。
27. [R27] goose Recipe — 本地 `reference_project/goose/crates/goose/src/recipe/mod.rs:44-121`；`documentation/docs/guides/recipes/subrecipes.md:12-45` — 已核实（本地源码：format version、json_schema、sub-recipe 隔离、禁止嵌套）。
28. [R28] Magentic + Temporal versioning/replay — 本地 `reference_project/agent-framework/python/packages/orchestrations/agent_framework_orchestrations/_magentic.py:274-340`；https://docs.temporal.io/develop/python/versioning — 已核实（Magentic facts/plan 自由文本、stall_count 3；Temporal 确定性 replay/patch 为活文档，Last updated 2026-10-28）。
29. [R29] Microsoft Agent Framework — 本地 `reference_project/agent-framework/README.md` — 已核实（本地源码：sequential/concurrent/handoff/group、checkpoint、HITL、A2A）。
30. [R30] Mastra — 本地 `reference_project/mastra/packages/core/src/agent/run-lease-fence.ts:1-9,26`；`docs/.../workflows/overview.mdx`；`docs/.../agents/networks.mdx` — 已核实（本地源码：lease fence 副作用前检查；networks 已弃用，理由难控制/难调试）。
31. [R31] OpenHands SDK 架构 — arXiv:2511.03690；本地 `reference_paper/.../sections/03_openhands_v1_architecture.tex:13-20,69-74,130-135,175-206`；`02_challenges.tex:64-66`；`04_evaluation.tex:9,31`；`06_discussion.tex:11` — 修正（崩溃恢复数字：中位 7.4 ms/p95 14.9 ms/max 32.1 ms；原文正文 `<20 ms` 与表 2 的 32.1 ms 自相矛盾；locator 修正为 13-20、69-74、130-135、175-206）。
32. [R32] A2A v1.0.0 — 本地 `reference_project/A2A/specification/a2a.proto:187-208,362-399,412-421,436-455`；`docs/specification.md:563-572,1987-1991,2125-2145`；CHANGELOG v1.0.0（2026-03-12） — 修正（AgentCard 8 个 REQUIRED 字段；TaskState 9 个值含 UNSPECIFIED；JWS 可选、JCS RFC 8785 排除 signatures；核心 proto 无 budget/usage；CancelTask 存在；extended card 需认证；version 是字符串）。
33. [R33] MCP Tools spec — https://modelcontextprotocol.io/specification/2025-06-18/server/tools — 已核实（annotations 不可信；outputSchema/structuredContent；isError；`tools/list_changed` 只是通知）。
34. [R34] MCP Lifecycle & Cancellation — https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle；https://modelcontextprotocol.io/specification/2025-06-18/basic/utilities/cancellation — 修正（取消细节在 utilities/cancellation；`initialize` MUST NOT be cancelled；`-32602` 是示例错误码；「发送方清理 pending」属实现推论）。
35. [R35] in-toto Statement v1 — https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md — 修正（subject 的 `name` 可选；「Subjects are assumed to be immutable」；按 digest 匹配；文档日期与 v1.1.x/v1.2.0 版本需按仓库实际）。
36. [R36] RFC 9334 RATS — https://www.rfc-editor.org/rfc/rfc9334.html — 修正（2023-01 发布；7 个角色：Attester/Verifier/Relying Party/Relying Party Owner/Verifier Owner/Endorser/Reference Value Provider；Passport 与 Background-Check 模型；无 endorsed/unendorsed claims 术语；新鲜度 timestamp/nonce/epoch ID）。原核查为 `wrong`，本文只采用修正后的角色模型，不采用原 claim。
37. [R37] RFC 6962 Certificate Transparency — https://www.rfc-editor.org/rfc/rfc6962.html — 已核实（2013-06 Experimental；Merkle log/SCT/STH/audit/consistency；上界 ceil(log2 n)+1）。
38. [R38] SemVer 2.0.0 — https://semver.org/spec/v2.0.0.html — 修正（无「保留迁移期」字样；标记弃用公共 API 须升 MINOR）。
39. [R39] OpenAI Agents SDK handoffs — https://openai.github.io/openai-agents-python/handoffs/ — 修正（`as_tool`「调用方保持控制」是合理推断，非原句；handoff 转移控制、默认传全部历史等已核实）。

### C. 论文与研究证据

40. [R40] `Towards a Science of Scaling Agent Systems` — arXiv:2512.08296 — 修正（官方题名无副标题；260 配置 × 6 benchmark × 5 架构 × 3 模型族；可分解财务 +80.8%、顺序规划 −70.0%；R²=0.373/0.413；best architecture 87%）。
41. [R41] `Why Do Multi-Agent LLM Systems Fail?`（MAST）— arXiv:2503.13657 — 已核实（1600+ traces/7 框架；150 条归纳；14 模式/3 类；κ=0.88）。
42. [R42] `The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management` — arXiv:2508.21433 — 已核实（SWE-agent + SWE-bench Verified、5 配置；masking 成本约减半、解出率与摘要相当或略高；hybrid 再省 7%/11%）。
43. [R43] `Beyond Token Savings: A Systematic Study of Context Compression in LLM Agents` — arXiv:2609.32961 — 修正（标题；约 35,000 runs、3 模型、SWE-bench Verified/Terminal-Bench 1.0；Terminal-Bench/Qwen 上 1/3 token 策略慢 20–80%；成功率相近解出不同任务）。
44. [R44] `Semantic Context Handoff with On-Demand Evidence for Long-Horizon Agents` — arXiv:2611.24357 — 修正（标题；150-task SWE-bench Pass@1 80.0→86.9；完整系统 43% fewer tokens/41% less wall-clock；证据常来自早期历史）。
45. [R45] `TRACE: Governing Memory Validity in Evolving Multi-Agent Systems` — arXiv:2609.33517 — 修正（标题；92.6–98.3% 可用/98.4–99.5% 拒绝；总体在最佳基线 3.8 分内；约 2.3× token 仅 STALE Type II 对比句）。
46. [R46] `When Agent Context Goes Stale: Incoherence in Volatile Agent Context`（Concord）— arXiv:2610.05281 — 修正（标题；46.4% fewer tokens 只在构造 stale-file 条件；未覆盖派生事实；配置带外变更正是动机但无单独评测）。
47. [R47] `Plan-and-Act: Improving Planning of Agents for Long-Horizon Tasks` — arXiv:2503.09572 — 修正（No Planner 9.85；+Planner 29.63；动态重规划 44.24；57.58 是 Plan-and-Act+CoT 且执行器训练，该列 No Planner 36.97；角色拆分收益不能仅靠 prompt 标注是推论）。
48. [R48] `Mixture-of-Agents Enhances Large Language Model Capabilities` — arXiv:2406.04692 — 已核实（AlpacaEval 2.0 LC win rate 65.1% vs GPT-4 Omni 57.5%）。
49. [R49] `Agent-as-a-Judge: Evaluate Agents with Agents` — arXiv:2410.10934 — 修正（83.88–90.44/60.38–84.15 是 black-box Alignment Rate；0.27/31.42 是 Judge Shift，不是反馈迭代漂移；正文 31.24 与表 31.42 矛盾；成本 $30.58/118.43 min vs $1,297.50/86.5 h）。
50. [R50] `AgentDojo: A Dynamic Environment to Evaluate Prompt Injection Attacks and Defenses for LLM Agents` — arXiv:2406.13352 — 已核实（97 tasks/629 cases；工具输出是不可信输入）。
51. [R51] `MCP Tool Poisoning in Agentic AI Frameworks: A Cross-Framework Measurement Study` — arXiv:2611.03555 — 已核实（9,720 cells；22.9% ASR；12.1% secret 外泄；模型级 0.4–49.7%；9 框架 23–26%；正则 20/45、7.2% FPR）。
52. [R52] `We Have All the Cards: Securing Agent Cards at the Operational Trust Boundary of the Agent2Agent Protocol` — arXiv:2611.18887 — 已核实（10 类攻击；36.1M 域名/310 真实 card；9 judge 25.8–92.3%；97.0% recall @1.7% FPR）。
53. [R53] `Don't Build Multi-Agents` — https://cognition.com/blog/dont-build-multi-agents — 已核实（Walden Yan，2025-06-12；fragile systems 原句；建议单线程线性、子 Agent 只问答）。
54. [R54] `How we built our multi-agent research system` — https://www.anthropic.com/engineering/multi-agent-research-system — 已核实（+90.2%；multi-agent ~15× chat、agent ~4× chat；token 解释 80% 方差；同步子 Agent 瓶颈；breadth-first 强项）。
55. [R55] `Agentless: Demystifying LLM-based Software Engineering Agents` — arXiv:2407.01489 — 已核实（SWE-bench Lite 32.00%、96 fixes、$0.70）。
56. [R56] `Agent Design Is Still Hard` — https://lucumr.pocoo.org/2025/11/21/agents-are-hard/ — 修正（「建议自己驱动 agent loop」是归纳；其余引用逐字核实；Vercel AI SDK 不再选择、原生 SDK 更可控）。
57. [R57] `Build Systems à la Carte` — PACMPL 2(ICFP) Article 79, 2018, DOI 10.1145/3236774 — 修正（deep constructive traces 不支持 early cutoff；普通 constructive/verifying traces 支持；原文没有「依赖缺失只是重算」；Skyframe 未注册依赖可导致 incorrect builds）。
58. [R58] Sagas — Garcia-Molina & Salem, SIGMOD 1987, p.249 — 已核实（补偿语义；中间状态可见；补偿可能失败/需重试）。
59. [R59] `Judging the Judges: Evaluating Alignment and Vulnerabilities in LLMs-as-Judges` + `Self-Preference Bias in LLM-as-a-Judge` — arXiv:2406.12624、arXiv:2410.21819 — 已核实（13 judge/9 examinee；最多差 5 分；GPT-4 self-preference）。
60. [R60] `Large Language Models Cannot Self-Correct Reasoning Yet` — arXiv:2310.01798 — 已核实（intrinsic self-correction 不可靠，可能变差）。
61. [R61] `When Retrieval Hurts Code Completion: A Diagnostic Study of Stale Repository Context` — arXiv:2605.14478 — 已核实（17 签名变更/5 仓库；15/17、13/17 引用过期签名；高 88.2/76.5 个百分点；无检索 0 过期但 1/17 通过）。
62. [R62] `A Survey of Agent Interoperability Protocols: MCP, ACP, A2A, and ANP` — arXiv:2505.02279 — 修正（原文没有「明确没有定量 benchmark」声明；Table 7 只是特性对比；未写「A2A 无取消」；二手综述会滞后）。
63. [R63] Bazel Skyframe / rustc incremental compilation — https://bazel.build/reference/skyframe；https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html — 修正（未注册依赖可导致 incorrect builds；失效 all-or-nothing；rustc 读取顺序错乱可 ICE；不存在「依赖缺失只是重算」的表述）。

### D. 本项目相邻模块设计文档（用于接口对齐；已核实）

64. [R64] `/tmp/kplan/work-design/modules/02-work-ledger.md` D3/D4/D8/D9 — 顶层 Run 唯一、child run 并行、`run_seq` tip、`LateResultArchived`、迁移/GC。已核实（设计文档）。
65. [R65] `/tmp/kplan/work-design/modules/05-pm-orchestrator.md` D4/D5/D8 — PM 填 6 项、runtime 补 8 项、Receipt 两维状态、事实三态、PM/Verifier 硬分离。已核实（设计文档）。
66. [R66] `/tmp/kplan/work-design/modules/07-worker-delegation.md` D1/D2/D5/D7/D8/D11/D12 — Sub-PM 子 Work、DelegationEnvelope、Submitted≠Accepted、权限只能收窄、预算树、WorkReceipt、上下文切片。已核实（设计文档）。
67. [R67] `/tmp/kplan/work-design/modules/06-plan-task-graph.md` D1–D11 — PlanRevision、Task/Attempt/Run、四类边、影响集、Accepted 只由验收 gate 写、并行准入、无进展检测。已核实（设计文档）。
68. [R68] `/tmp/kplan/work-design/modules/12-context-compiler.md` D1/D3/D4/D8/D9 — 单一编译路径、per-request attestation、L0–L3、结构化 checkpoint、证据句柄、revision/digest。已核实（设计文档）。
69. [R69] `/tmp/kplan/work-design/modules/08-worker-runtime.md` D3/D4/D6/D11 — 机械 Profile、Run 内冻结、默认收紧/停止委派、salvage pipeline。已核实（设计文档）。
70. [R70] `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md` §1/§4/§6（及《Kiana_Work_对话记录.md》2026-11-08 原话） — 异构集群、模块化 SDK、PM/Worker、动态用人、三臂评测。已核实（用户文档）。

### 未采用为决策依据的论断（含修正）

以下条目在核查中被判为 `partial`/`wrong`，本文只采用修正后的内容；原始表述不支撑任何决策：

- **RFC 9334 原 claim**「Attester 自签证据 / Verifier 自行采集证据 / endorsed vs unendorsed claims」：核查为 `wrong`；采用修正后的 7 角色、Passport/Background-Check、Evidence/Endorsements 区分 [R36]。
- **Build Systems à la Carte 原 claim**「deep constructive traces 支持 early cutoff」：方向相反；采用修正后的「普通 constructive/verifying traces 支持 early cutoff，deep constructive 放弃它」[R57]。
- **Skyframe/rustc 原 claim**「依赖缺失只是重算」：原文没有；未注册依赖可导致 incorrect incremental builds [R63]。
- **A2A 原 claim**「AgentCard 7 个必填 / 8 个命名状态 / 无取消」：修正为 8 个 REQUIRED、9 个枚举值（含 UNSPECIFIED）、CancelTask 存在 [R32]。
- **OpenHands 原 claim**「崩溃恢复 <20 ms」：原文正文与表 2 矛盾；采用中位 7.4/p95 14.9/max 32.1 ms [R31]。
- **Agent-as-a-Judge 原 claim**「0.27%/31.42% 是反馈迭代漂移」：实为 Judge Shift（与人类共识的绝对偏差）；不采用 [R49]。
- **Plan-and-Act 原 claim**「9.85→57.58 是 Planner/Executor 拆分的增益」：配置不对；9.85 是 No Planner，+Planner 29.63，57.58 是带 CoT 且执行器训练；不采用 [R47]。
- **OpenAI handoffs 原 claim**「as_tool 调用方保持控制」为原句：属合理推断；本文不把它当原文 [R39]。
- **SemVer 原 claim**「保留迁移期」：规范无此字样；只采用「弃用须升 MINOR」[R38]。
- **Agent Interoperability Survey 原 claim**「明确没有定量 benchmark / A2A 无取消」：原文无此声明；不采用 [R62]。
- **Ronacher 原 claim**「建议自己驱动 agent loop」：属归纳；只采用「不再选择 Vercel AI SDK、原生 SDK 更可控」[R56]。
- **MCP cancellation 原 claim**「发送方清理 pending」：属实现推论；只采用「接收方释放资源、发送方 SHOULD 忽略迟到响应」[R34]。

### 未核实项（不进入决策）

- gap 15：Parnas 1972（信息隐藏）、Proof-Carrying Code、Maven semver 破坏性变更实证研究未能打开（403/404/重定向失败），因此本文没有引用这些经典文献；Q6 的 SDK 边界只依据仓库现状与 [R56][R31][R40]，不宣称有经典理论证明。
- gap 9/16/30：WebSearch 配额耗尽（200 次共享上限），Google ADK、OpenAI Agent Builder、AWS Bedrock Agents、TVCache 等未覆盖；本文不引用未打开的页面。
- gap 7/13/14/17/18/19/21/22/24/25/28：没有找到直接研究「profile 字段级失效」「context strategy attestation」「A2A Work/Run 映射」「false completion 率」「capability registry 退役」的公开论文/实现报告；相关决策是工程判断，必须用第 9 节的实验验证。
- gap 26：TVCache 只验证 RL 后训练中的前缀缓存安全，不涉及版本感知上下文缓存；不作为本模块证据。
- gap 29：Anthropic 博文没有 PM+Worker 的直接 token 倍数；15× 是 multi-agent vs chat，不能外推为 PM+Worker 成本。
