# 07 派工契约与 Sub-PM 边界（Worker Delegation）

> 模块 id：`worker-delegation`；状态：v1 设计裁决；适用范围：Work 模式下的 PM → Worker / PM → Sub-PM → Worker 派工。
>
> 一句话结论：**Sub-PM 不是新进程、不是新会话、也不是更大的 Worker，而是同一 Work 账本里的一级子 Work（depth 1、role=SubPm），只获得调度权；派工是运行时对象（typed envelope），不是一段提示词；验收不由 Sub-PM 或 Worker 自签；v1 只允许一层 Sub-PM，并用“准入 + 工具撤除 + 调度器 capability”三重硬保证，不靠提示词约束。**

## 职责与边界

### 本模块负责

- 定义 Worker / Sub-PM 的派工契约：目标切片、不可动约束、可动范围、冻结接口、上下文切片、权限天花板、多维预算、验收标准、回执 schema。
- 定义 Sub-PM 的身份、生命周期与职责边界：能做什么、不能做什么、何时必须停、何时交回父级。
- 定义派工树的准入规则（要不要开 Sub-PM、能不能开、开几个）与一层硬上限。
- 定义子 Work / 子 Run 的归属、进度共享、交付物认领、回执准入、父级复核与撤销协议。
- 定义与 `pm-orchestrator`、`work-ledger`、`acceptance-gate`、`approval-center`、`fact-version`、`context-builder`、`worker-runtime`、`kiana-evals` 的接口和失败语义。
- 给出 Kiana 现状差距、落地 crate/文件、迁移与可证伪验证方案。

### 本模块不负责

- 不负责 PM 如何拆解用户目标、如何决定下一步；那是 `pm-orchestrator` 的职责。本模块只对 PM 提出的派工方案做准入和契约化。
- 不负责验收算法本身；`acceptance-gate` 决定 Accepted / Rejected / Unverified，本模块负责把验收标准、产物版本、证据和 test provenance 绑定进契约与回执。
- 不负责审批策略本身；`approval-center` 决定 Allow / Deny / Ask，本模块负责权限天花板收窄、按 Run 绑定审批、拒绝“子级失败转交父级重试”。
- 不负责事实版本存储；`fact-version` 负责事实、失效与重检，本模块只引用其 revision/fingerprint 并要求回执声明适用版本。
- 不负责 UI；TUI/desktop/RPC 只消费 Work 树、进度板、回执摘要和撤销事件。

### 边界原则

1. **契约是运行时对象。** 机器可检查的字段必须结构化；提示词只承载叙事说明，不作为权限、预算、验收的依据。
2. **Sub-PM 有调度权，没有扩权、改目标、改验收、自签验收、对外批准的权利。** 这五条是不可协商的硬边界。
3. **一层是 v1 产品选择。** 一层不是研究结论，也不假设永久不变；但任何扩展都必须同时改准入、工具撤除、capability 与预算，不能只改一个配置。
4. **父级看有界视图。** 父级默认只读回执、进度板和证据引用，不接管子级 transcript，不替子级执行。
5. **提交不等于接受。** 子级最高只能把回执标为 Submitted；Accepted 只能由独立验收门给出，且绑定实际受检的产物版本。
6. **旧结果不能覆盖新结果。** 所有写路径带 epoch；晚到回执只能进历史，不能改变当前状态。
7. **失败关闭。** 契约不完整、版本不匹配、证据不足、权限不在天花板内，一律拒绝派工或拒绝准入，不“先跑起来再说”。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 编号 | 来源 | 内容 | 落到本模块 |
|---|---|---|---|
| U1 | 用户 | 用户体感始终与同一个助手对话，内部围绕 Work 组织；Work Agent 像 PM，只思考和指挥，按需组队。 | PM 与 Worker/Sub-PM 分层；派工树对用户透明，不作为主交互入口。 |
| U2 | 用户 | 动态用人：PM 自己决定需要多少员工、怎么安排，不预设固定岗位。 | 不做固定班组；由 `DelegationGate` 按任务结构决定“不派 / 单 Worker / 扁平并行 / Sub-PM”。 |
| U3 | 用户 | 特别复杂的项目可以让 Sub-PM 管局部。 | Sub-PM 被限定为“一个有独立依赖、独立验收的子块”的负责人，不是任意层级的经理。 |
| U4 | 用户 | Sub-PM 获得调度权，但不能扩大权限、不能改变总目标、不能绕过审批、不能自签验收。 | D7 权限收窄；D2 目标哈希与不可动约束；D5 独立验收；D9 撤销；这是本模块第一硬约束。 |
| U5 | 用户 | 派工必须说明交付物、可动范围、预算、验收。 | D2 envelope 必填字段；D3 准入；D8 预算；D5 验收。 |
| U6 | 用户 | 运行时共享任务归属与进度；父级可复核和撤销。 | D10 交付物表/租约/进度板；D13 复核/续派/重派；D9 撤销协议。 |
| U7 | 用户 | 第一版只做一层 Sub-PM；旧 Worker 被撤销后不能覆盖最新结果。 | D6 一层硬保证；D9 epoch fencing + 终态 CAS。 |
| U8 | 用户 | 小任务一个 Worker；只有能独立推进才并行；只有“整块有依赖和验收”才开 Sub-PM；先跑通 PM+1 Worker 再上 Sub-PM。 | D3 默认拒绝；D6 特性开关默认关闭；落地顺序 P0→P4。 |
| U9 | 用户 | 用同一个 DeepSeek、相同仓库快照、相同验收，比较单 Agent / PM+单 Worker / PM+按需并行；看独立验收率、误判完成率、全链路 token 与耗时。 | 验证与评测一节；额外加 C-flat 对照臂隔离 Sub-PM 贡献。 |
| R1 | 调研新增 | 派工信息拆成“静态 Agent 定义 + 每次派工的任务说明”两层，比把全部约束塞进静态定义更可复用。[1][3] | D2：`AgentDefinition`（静态）+ `DelegationEnvelope`（每次）。 |
| R2 | 调研新增 | 派工 brief 至少要有目标、边界、输出格式、工具提示；否则子级容易跑偏。[4] | D2 的 `goal / non_goals / report_schema / permission` 必填。 |
| R3 | 调研新增 | 权限用可衰减的 capability caveat 表达，比在提示词里写“不要越权”可检查。[32] | D7 `CapabilityToken::narrow`，只允许收窄。 |
| R4 | 调研新增 | 预算应做父子树、多维度、可预留/回收；单一 token 上限会漏掉工具调用、延迟和成本。[12][28] | D8 多维 `Budget` + 预留/退款/汇总。 |
| R5 | 调研新增 | 旧尝试的结果要用 epoch/fencing 拒绝晚到写，不能只发取消信号。[31][14] | D9 `delegation_epoch` + `apply(epoch)`。 |
| R6 | 调研新增 | 计划板要有 revision CAS、条目/字节上限、请求幂等和按链路上限，否则会变成第二个无界上下文。[8] | D4 有界 plan board；D10 进度板上限。 |
| R7 | 调研新增 | 进度用“五问”台账显式记录，并在连续无进展时停，而不是让模型自由循环。[9][18] | D4 stall=3 触发父级复核。 |
| R8 | 调研新增 | 回执要经过准入：授权、时效与取代、适用性、证据绑定；准入不等于验收。[24] | D11 A/T/U/P 四门 + 单独验收门。 |
| R9 | 调研新增 | 一家产品的“工具不出现在子级工具表”比“提示词禁止”更硬；但仅过滤一个工具名不够，控制族要整体撤除。[1][3][10] | D6 工具撤除 + 调度器 + 存储准入三层。 |
| R10 | 调研新增 | 编码任务的多 Agent 并行收益不稳定，顺序/同文件任务是负例；Sub-PM 应有可判定的拒绝条件。[20][5] | D3 硬否决条件，默认拒绝。 |
| R11 | 调研新增 | 撤销后的补偿应按反向依赖执行，部分完成要保留回执与证据。[30] | D9 撤销协议 + 补偿; D11 partial receipt。 |
| R12 | 调研新增 | 回执中的“结论”要分已核实/给定/待查/待推导/猜测，不能把模型陈述当事实。[18][24] | D11 `ClaimKind` + `EvidenceRef`。 |
| R13 | 调研新增 | 父级上下文要按“阻塞/冲突/需决策/最近”排序并限流，否则长上下文会稀释关键信息。[37][29] | D13 复核视图预算与优先级。 |
| R14 | 调研新增 | 不要用 LLM 摘要替代确定性掩码；摘要可能丢掉最新失败证据。[23][29] | D12 确定性投影 + 证据引用，不做 LLM handoff 摘要。 |

**哪些不是用户说的：** 一层硬上限、gate 阈值、预算预留/退款、epoch fencing、A/T/U/P 回执准入、plan patch 白名单、交付物租约、控制族撤除，都是调研与工程推导，不是用户原话。用户明确的是“Sub-PM 只有调度权、不能扩权/改目标/绕过审批/自签验收”“第一版一层”“小任务一个 Worker”“旧 Worker 不能覆盖新结果”。本模块把用户的边界具体化为可检查机制；机制细节由本设计拍板。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code Subagents [1] | 静态 subagent 定义（tools/model/permissionMode 等）+ 每次派工的任务消息；子级拿到独立上下文；子级未达深度上限时保留 Agent 工具，达到上限时从工具表撤除（fork 例外保留但调用返回错误）；默认并发 20；总 spawn 数无上限；fork 子代理继承父对话。 | “静态定义 + 每次任务”两层；工具撤除；独立上下文；fork 不能当并行 Worker；默认并发上限。 | 默认 3 层、环境变量可降到 1 层，说明“一层”不是其产品假设；fork 的继承语义不适合写权限隔离；没有 typed 契约与验收门。 |
| Claude Code Agent Teams [2] | 共享任务列表 + 文件锁认领；lead 固定；teammate 不能继续开 team；权限在 spawn 时从 lead 继承；实验特性默认关闭；建议 3–5 个 teammate。 | 交付物认领、文件/路径互斥、共享任务板、lead 不亲自接管。 | 权限继承而非收窄；没有 Sub-PM 这一层；文件锁不是账本 CAS；实验特性不能作为生产保证。 |
| ClaudeCode 参考源码 [3] | `ALL_AGENT_DISALLOWED_TOOLS` 等常量（本地快照对非 ant 子代理直接禁用 Agent 工具）；fork 提示“不要 spawn 子代理”；子代理结果含 usage/totalToolUseCount 等；后台任务被 kill 时返回带 usage 的 partial result；coordinator 用 task-notification 异步通知，不轮询。 | 工具撤除清单；回执带 usage；部分结果保留；通知而非轮询；后台任务与前台解耦。 | 源码是产品实现，不是规范；该快照的“非 ant 直接禁用 Agent”与当前官方文档的默认 3 层存在版本差异；其“禁止”主要靠工具表与提示词；没有 Work 账本和 epoch；不能直接照搬其层级策略。 |
| Anthropic 多 Agent 研究 [4] | orchestrator-worker；研究型任务 +90.2%；约 15× token；简单查询会过度派工；编码任务并行化程度低；brief 要目标、边界、输出格式、工具提示。 | brief 四要素；按任务类型决定是否派工；父级只综合、不接管；成本要计入。 | 公开描述没有“只能一层”的结论；研究型收益不能外推到编码；没有 typed 验收或预算树。 |
| Cognition “Don't Build Multi-Agents” [5] | 反对并行子代理写同一份代码；主张单线程线性代理、共享完整上下文与决策；隐式决策冲突是核心失败。 | 同一文件/同一决策链禁止并行写；派工必须带共享决策与接口；组合版本统一验收。 | 不是“永不并行”；对只读调研、互不重叠的模块可以并行；其“完整上下文共享”在 Kiana 要用有界决策引用实现。 |
| OpenAI Agents SDK [6] | handoff（转移控制）与 agents-as-tools（保留控制）两种多 Agent 组合。 | Sub-PM 用 agents-as-tools 语义：父级保留所有权，Sub-PM 是工具，不是控制转移。 | handoff 会把最终答复权交出去，不适合 PM 保留验收与对外答复；SDK 不提供 Work 账本/预算/epoch。 |
| A2A 协议 [7] | Task 有 id/contextId/status/artifacts/history；状态含 submitted/working/input-required/completed/canceled/failed/rejected/auth-required；CancelTask 请求取消；终态再取消返回 `TaskNotCancelableError`；SubscribeToTask 对终态返回 `UnsupportedOperationError`；无 budget/depth/version/epoch 字段。 | 状态机、contextId 关联、artifact 列表、input-required 非终态、取消是请求不是命令。 | 协议本身不保证预算、深度、权限、版本；不能把 A2A 当契约；Kiana 需要自己的扩展字段。 |
| deer-flow agent-teams [8] | 共享任务板有 revision、expected_revision CAS、request_id 幂等；板 20 条/16KB；单条 handoff 链最多 12 次请求；结果上限 6000 字节；条目有 available 标志。 | 有界板、CAS、幂等、按链路上限、结果截断、available 语义。 | 配置 revision 不保证多字段原子；没有 Sub-PM 角色；没有验收门；不能直接当持久账本。 |
| Microsoft Magentic [9] | task ledger + progress ledger；progress 五问；连续 stall 上限（默认 3）触发重规划；ledger 只保留摘要。 | 五问进度；stall 阈值；有界 ledger；计划与进度分离。 | 没有权限/预算/Work 身份；ledger 是编排内存态，不是可恢复账本；不能把摘要当验收证据。 |
| opencode [10] | 子会话默认 depth 1；父子链；超深返回工具失败；权限继承+agent 白名单；只允许后台子代理；中断向下传播；区分显式取消与服务端关闭；子会话完成保留可恢复记录。 | 默认深度 1、链式解析、准入拒绝、后台化、取消传播、显式取消 vs 关闭。 | 只有深度和工具层，没有契约 envelope、预算树、验收门、交付物表；默认 1 层是产品选择而非证据。 |
| Cline SDK [11] | spawn_agent 输入是 systemPrompt+task；子代理不继承父级审批，需用户单独批准；曾出现“一个 y 批准了多个审批”的隔离缺陷；取消≠失败；usage 聚合到父级。 | 审批隔离、按子代理绑定、取消与失败分开、用量聚合、显式状态。 | 输入过薄（无契约/预算/验收）；审批隔离曾出事故，说明必须做按 Run 绑定与测试；没有 Sub-PM。 |
| pydantic-ai [12] | request_limit（默认 50）等 usage limits；deadline 继承；嵌套取消语义仍有未关闭 issue；usage 按 agent 归因；ContextVar 总用量。 | 多维度用量上限、deadline 继承、按 agent 归因、总用量聚合。 | 嵌套取消未解决；没有 Work 级预算预留/退款；limits 不等于契约。 |
| Google ADK [13] | AgentTool 运行子 agent 使用空 session；state_dict 浅拷贝；temp 状态按 delta 回传；子 run 继承 run_config.max_llm_calls（默认 500）；abort 可转发；只返回最后事件。 | 子级独立会话、状态只回传 delta、abort 传播、调用上限继承。 | 空 session 可能缺上下文；浅拷贝有共享风险；500 次上限过宽；只返回最后事件会丢证据；无 Sub-PM/验收。 |
| DBOS [14] | 子 workflow 有确定性 ID、parent workflow id、owner_xid、deadline 继承；child 身份可幂等恢复。 | 子 Work 身份可重放、parent 链、owner 归属、deadline 继承、幂等。 | 是持久工作流引擎，不处理模型权限/验收/上下文；不能为了这些能力引入整个引擎。 |
| Kiana 现状 [15][16] | Work v2 账本、header 权威、单活跃 Run CAS、`task` 把子任务作为 active Work 的新 Run、`WorkRequest.depth` 仅记录、工具过滤只匹配 `task`、无 Sub-PM 角色。 | 复用 Work 账本、activeRunId CAS、Run 终态、后台任务、`WorkResult` 的 usage/evidence。 | 当前形态不能并行同 Work 子任务；不能表达 Sub-PM；没有契约、gate、预算树、验收门、epoch。 |

**共同模式：** 成熟实现都保留一个“父级不亲自执行、子级独立上下文、工具按角色裁剪、回执带用量、后台通知”的骨架；差别在契约厚度和权限/验收隔离。

**共同缺口（本模块要补的）：** 没有一家同时做到：typed 目标/范围/预算/验收契约；Sub-PM 独立一层且有调度权无扩权；可判定的派工准入；按 Work/epoch 的晚到写拒绝；交付物认领 + 租约；独立验收门绑定实际产物版本；父级只读有界视图；控制族按角色整体撤除。Kiana 不能只抄其中一家的层级数字，必须补这组机制。

## 研究证据（支持 / 反面，分开列）

> 证据强度说明：以下是机制/工程证据，不是“Sub-PM 一定更好”的直接证据。多数论文测的是单 Agent 或扁平多 Agent；没有可核实的论文直接对照“PM + 一层 Sub-PM + Workers”与“PM + 扁平 Workers”。因此本模块把证据用于**约束设计**（怎么防止已知失败），不用于**证明收益**；收益必须由本模块自己的评测回答（见“验证与评测”）。

### 支持本设计的机制证据

| 编号 | 来源 | 支持什么 | 不支持什么 |
|---|---|---|---|
| S1 | Anthropic 多 Agent 研究 [4] | 研究型任务 orchestrator-worker 比单 Agent 高约 90.2%；brief 四要素；复杂任务才值得多 Agent；父级综合、子级执行。 | 不支持编码任务默认多 Agent；不支持无限层级；15× token 说明必须设预算门。 |
| S2 | Magentic [9][18] | 显式 task ledger + progress ledger；五问进度；stall 阈值；消融显示 ledger 对成功率有实质贡献（报告为约 -31% 当移除）。 | 不支持让 Sub-PM 自由循环；不支持把 ledger 当验收证据。 |
| S3 | Plan-and-Act [19] | 显式 planner + executor 分离，在长程任务上明显优于无 planner 基线（报告 57.58 vs 9.85）。 | 不支持无约束重规划；其“不改写用户目标”是合理引申而非论文逐字结论；不支持把 planner 输出当事实。 |
| S4 | Semantic Context Handoff [23] | 紧凑语义状态 + 证据定位优于全历史：报告 86.89 vs 68.00，token 208.6k vs 1713.3k；43%/41% 是相对最强任务性能基线。 | 不支持 LLM 摘要替代证据；不支持跨版本混合上下文。 |
| S5 | TRACE [24] | 回执准入四门（主体/时效/适用版本/证据绑定）能拦截“过期/越权/无证据”的结论；报告成功率提升与约 2.3× token 成本。 | 不支持把回执准入当验收；不支持无条件相信回执；Restore/Reset 0% 是条件级结果，不是普遍结论。 |
| S6 | Concord [25] | 文件变更后旧工具观察失效；受控实验支持“观察需带版本并重检”；报告 40/40 任务全部模型受益。 | 未覆盖所有派生事实与未执行决策；不支持“只删上下文就能继续用旧计划”。 |
| S7 | Macaroons [32] | capability 可衰减（caveat 只能收窄）；适合表达工具/资源/到期等限制；可用于“子级不能扩权”。 | 原文 caveat 示例不包含“路径”；有微基准，不是多 Agent 实证；不支持把 token 当完整沙箱。 |
| S8 | Sagas [30] | 长事务按子事务分解、失败按反向补偿；两层结构可映射“父契约—子契约”。 | 不支持自动推导补偿语义；不支持所有操作都可补偿。 |
| S9 | Kleppmann 分布式锁 [31] | fencing token 可拒绝旧持有者的晚到写；TTL 锁不足以保证互斥。 | 不解决语义冲突；不支持把 epoch 当合并算法；需要存储侧检查。 |
| S10 | Build Systems à la Carte [22] | 声明依赖、局部失效、早切断（early cutoff）：输出哈希不变则不传播失效。 | 不保证模型能列全依赖；不支持把构建系统当任务规划器。 |
| S11 | MAST [17] | 多 Agent 失败可归为规格/协调/验证等类别；Figure 1 报告类别占比 44.2/32.3/23.5；验证与终止是重灾区。 | 分类来自 150 条标注轨迹，1,642 条是标注规模；不支持“增加层级就能解决”；不支持把类别占比当因果。 |
| S12 | SWE-Bench+ [33] | 测试通过可能被泄漏/污染：32.67% 的成功补丁在 issue/评论中直接给出解法，31.08% 的通过补丁测试不足；剔除后 SWE-Agent+GPT-4 从 12.47% 降到 3.97%。 | 不支持“所有测试都不可信”；支持 test provenance 与独立验收，不支持只看 pass/fail。 |
| S13 | Agentless [39] | 简单“定位—修复—验证”流水线在 SWE-bench Lite 上约 32%、$0.70，说明复杂编排不是默认答案。 | 不支持所有任务都用 Agentless；支持先做基线、再证明层级收益。 |
| S14 | Context Rot / Lost in the Middle [37] | 18 个模型、194,480 次调用显示上下文变长会非均匀降低召回；单个干扰项也会伤害。 | 不支持“越长越好”；不支持把父级视图做成全量日志。 |
| S15 | Complexity Trap [29] | 确定性掩码/减少旧观察优于让 LLM 反复总结；摘要可能隐藏最新失败。 | 不支持“只给摘要”；支持结构化投影 + 证据引用。 |
| S16 | TVCACHE [27] | 工具观察缓存键应包含工具历史与环境；sandbox snapshot 是可选节点状态，不是键的组成。 | 不支持缓存不校验环境；不支持把缓存命中当事实正确。 |
| S17 | Beyond Token Savings [28] | 35k 次运行显示 token 下降不等于延迟/成功率改善，部分设置慢 20–80%。 | 不支持只报 token；支持全链路 wall-clock 与验收率。 |
| S18 | MasRouter [21] | 运行时路由任务到不同协作模式/角色，比固定拓扑更合理；报告效果与成本改进。 | 不支持用 LLM 分类器单独决定高风险派工；支持确定性 gate + 可审计理由。 |
| S19 | OpenAI Agents SDK [6] | agents-as-tools 保留父级控制权；handoff 转移控制。 | 不支持把最终答复权交给 Sub-PM。 |
| S20 | DBOS / opencode [14][10] | 子任务身份可幂等恢复；区分显式取消与服务端关闭；取消要传播。 | 不支持把“进程退出”一律记为失败；不支持用取消代替 fencing。 |

### 反面证据与限制

| 编号 | 来源 | 反面结论 | 对本设计的含义 |
|---|---|---|---|
| C1 | Scaling Agent Systems [20] | 260 个配置、5 种架构、3 个模型族；多 Agent 收益高度依赖任务结构；编码任务中心化配置平均 -3.1%，终端任务 -19.2%；基线单 Agent 超过约 45% 时，多 Agent 出现负交互。 | Sub-PM 默认关闭；编码顺序/同文件任务硬拒绝；先测基线再开；不能把研究型数字搬到编码。 |
| C2 | Cognition [5] | 并行子代理写同一份代码会因隐式决策冲突而失败；完整上下文共享也不保证一致。 | 写范围必须互斥；同一文件/同一热点的并行一律不批；组合版本统一验收。 |
| C3 | Anthropic 研究 [4] | 编码任务并行化程度低；多 Agent 约 15× token；简单查询不应派工。 | 不按“复杂”主观判断开 Sub-PM；用可判定 gate；总成本上限；简单任务单 Worker。 |
| C4 | SWE-Bench+ [33] | 测试污染/泄漏会让“通过”虚高：32.67% 成功补丁的解法直接来自 issue/评论，31.08% 通过补丁测试不足；剔除后 SWE-Agent+GPT-4 12.47%→3.97%。 | 验收必须记录 test provenance、运行身份、环境；父级提供的测试与隐藏测试分开；禁止只看模型自报。 |
| C5 | 检索伤代码补全 [26] | 检索上下文可能引入噪声，甚至伤害代码补全；并非所有“更多上下文”都更好。 | 上下文切片按版本与适用域给；不把全库检索结果灌给 Worker；父级视图有界。 |
| C6 | Beyond Token Savings [28] | token 减少可能伴随更慢、更差；通信开销真实存在。 | 预算必须多维度；评测看 wall-clock 与验收率；Sub-PM 的协调成本计入总账。 |
| C7 | 自纠正研究 [35] | 仅靠提示让模型自检/自纠正不可靠，甚至可能把对的改错。 | Sub-PM/Worker 不能自签验收；自检只能作为提交前检查，不作为裁决。 |
| C8 | LLM-as-judge [36] | 强模型 judge 可超过 80% 人类一致率，但存在位置、长度、自我偏好等偏差；不能当唯一裁决。 | 父级复核是建议；验收优先确定性测试 + 独立 verifier；必要时换模型/盲评/人工抽检。 |
| C9 | Context Rot / Lost in the Middle [37] | 长上下文会稀释关键信息；中间位置最差。 | 父级只读回执/板/证据引用；按阻塞/冲突/需决策/最近排序；不读全量 transcript。 |
| C10 | MAST [17] | 规格不清、协调失败、验证不足是多 Agent 主要失败；角色提示不能替代结构。 | envelope 必填规格；回执准入；独立验收；不能只写“你是 Sub-PM”。 |
| C11 | LLM-Modulo / PlanBench [34] | LLM 不能可靠自验证长计划；需要外部 critic/verifier。 | plan_patch 白名单 + 不变式检查；父级复核；不能把 Sub-PM 计划当已证明。 |
| C12 | A2A [7] | 协议没有 budget/depth/version/epoch；CancelTask 只是请求。 | 不把 A2A 当保证；Kiana 自己实现深度、预算、epoch、验收；A2A 只做对外映射。 |
| C13 | Claude Code [1] | 默认允许 3 层，说明“一层”不是行业共识；其 fork 例外也说明工具撤除需要按入口细化。 | 不宣称一层普遍更优；一层是 v1 风险控制；评测通过后再讨论扩展；工具撤除要覆盖 fork/后台/新入口。 |
| C14 | 研究空白 | 未找到可核实的“Sub-PM 一层 vs 扁平 Worker”直接对照；Sub-PM 的净收益未被证明。 | 这是最大风险；默认关闭；用 C-flat 对照臂；未达标不开启。 |

## 设计决策（D1, D2...）

### D1. Sub-PM 是同一 Work 账本内的子 Work，不是同 Work 的另一个 Run

**决策**

- 在现有 `DurableWorkStore` 的同一文档/同一 owner conversation 内建立 Work 树：root Work 是 PM 的交付账本（depth 0，role=Pm）；Sub-PM 是 depth 1、role=SubPm 的子 Work；Worker 是 depth 1（PM 直接派工）或 depth 2（Sub-PM 派工）的子 Work。
- 每个子 Work 有独立 `work_uid`、独立 `activeRunId`、独立状态、独立预算和独立回执；父 Work 的 `activeRunId` 不被子 Work 占用。这样并行发生在 Work 树层，而不是打破“一个 Work 最多一个非终态 Run”。
- 子 Work 身份在准入时分配一次，并记录在父 header 的 `delegations: { contract_id -> { work_uid, seq, role } }`；同一 `contract_id` 重试返回既有子 Work，不重复创建。`contract_id` 由 `(parent_work_uid, delegation_seq, stable request_id)` 派生，`delegation_seq` 父级单调递增。
- header 增加：`parent_work_uid`、`parent_run_id`、`root_work_uid`、`delegation_depth`、`delegation_seq`、`role`、`contract_id`、`goal_hash`、`delegation_epoch`、`can_delegate`、`delegations`。旧记录读为 `None/0`，视为 legacy 根 Work。
- 没有 active Work 时，保持当前扁平行为：`task` 生成一个独立 Work（depth 0、role=Worker、无 parent），不能开 Sub-PM、不能继续派工；需要 Sub-PM 必须先有显式 root Work。这避免“主会话隐式变成 PM Work”的歧义。

**理由**

当前 `task` 把子任务作为 active Work 的一个新 Run；而 Work 域模型规定同一个 Work 最多一个非终态 Run，所以同一 Work 下无法并行多个 Worker。把子任务提升为子 Work，既保留“Work 是交付身份”的语义，又让每个子任务有自己的 Run/预算/回执/恢复点；失败只影响子 Work，不把父 Work 的 activeRunId 拖死。独立 Work 也天然支持“撤销后旧结果不覆盖新结果”：每个子 Work 有自己的 epoch 与历史。

**依据**

[15]（单活跃 Run、header 权威、runs map、parentRunId 现状）；[16]（`task_tool.rs` 把 delegation append 到 active Work，`work_lifecycle.rs` 的 `WorkAlreadyExists` 拒绝第二个非终态 Run）；[14]（子 workflow 幂等身份与 parent 链）；[6]（agents-as-tools 保留父级控制权）。

**反面证据与应对**

- 反面：账本/树查询复杂；子 Work 可能被 `/work use` 误当成用户主 Work；跨会话子 Work 的 owner 语义复杂。
- 应对：子 Work 默认不出现在用户 focus 列表，只在 `/work tree` 和父 Work 下展示；`owner_conversation_id` 继承 root；`/work use` 只允许 root；为树查询加索引与快照测试；跨会话引用 v1 明确不支持，遇到外部 owner 拒绝创建并提示。
- 反面：父 Work 的 `activeRunId` 与 PM 主会话轮次关系可能混淆。
- 应对：明确 root Work 允许零 Run；若宿主把 PM 一轮记为 Run，仍遵守同一 Work 单活跃 Run。PM 的“思考”不因派工变成多个 Run。

**被否决的备选**

1. **同 Work 多 Run 并行**：直接违反 activeRunId 不变式；会让 header 的当前执行者失去唯一性；否决。
2. **独立 Work + `reference_only`/fork_copy**：现有 W1–W6 下引用是只读，fork 是复制新 Work；两者都不能表达“子级在授权范围内可写但归属父 Work”；否决。
3. **另建 Sub-PM 存储/数据库**：双权威、迁移与恢复复杂；否决。
4. **把 Sub-PM 做成一个超大 Run 内的逻辑分组**：无法独立恢复、无法独立验收、无法独立撤销；否决。

### D2. 派工契约采用“静态 Agent 定义 + 每次 DelegationEnvelope”两层，必填字段最小但完整

**决策**

`DelegationEnvelope` 是运行时对象，所有字段经 `kiana-json` 稳定序列化。必填（缺失即拒绝派工）：

1. `contract_id / request_id / parent_work_uid / parent_run_id / parent_epoch`；
2. `role`（Worker | SubPm）与 `delegation_depth`；
3. `goal.objective`、`goal.deliverables[]`（至少 1 个，id 唯一）、`goal.non_goals[]`（允许空数组，但字段必须显式）、`goal.parent_goal_hash`；
4. `constraints[]`（不可动约束；允许空数组，但空表示“无额外约束”，不是“未填写”）；
5. `scope`：`writable[]`、`readonly[]`、`exclusive[]`、`shared_hot_files[]`；写任务的 `writable` 不得为空；只读任务必须 `readonly=true` 且 `writable=[]`；
6. `interfaces[]`：冻结接口（id、路径/符号、版本哈希、owner）；多 Worker 或 Sub-PM 必填，单 Worker 可为空；
7. `context`：单一 base fingerprint + observations/decisions 引用（D12）；
8. `permission`：工具 allow/deny、路径、网络域、审批模式、只读、沙箱 profile（D7）；
9. `budget`：至少 `tokens` 或 `wall_clock_ms` 之一，且 `tool_calls`/`model_calls`/`turns` 至少一个；Sub-PM 另需 `max_workers`、`max_concurrent`；
10. `acceptance`：criteria[]、policy、test_provenance、独立 verifier 要求（D5）；
11. `report_schema`：版本化 schema id（D11）；
12. `deadline_ms` 或显式 `None`；`compensation[]`（允许空，但必须显式）；
13. `plan_rights`：Worker 必须为 `none`；Sub-PM 只能是 D4 白名单；
14. `children`：Worker 必须为 `None`；Sub-PM 必须有 `ChildLimits`。

Sub-PM 额外必填：`interfaces`、`plan_rights`、`children`、`max_workers`、`goal.deliverables >= 2`。所有字符串/数组有长度上限；`objective` 非空；`deliverables` 的 write scope 必须是父 scope 的子集；验收 criteria 必须至少一条可外部检查；未知字段进入 `extra`，不参与权限/预算/验收判断。

**理由**

Claude Code 的 subagent 定义与每次任务消息分离，说明“静态能力”和“本次任务”不是一回事；Anthropic 的 brief 四要素说明只给一句 prompt 会缺边界与输出格式；MAST 的规格失败说明结构化规格比角色提示更重要。Kiana 现在的 `TaskRequest` 只有 description/prompt/subagent_type/run_in_background/acceptance_criteria，缺范围、权限、预算、接口、上下文版本，无法做机器检查。

**依据**

[1][3][4][17][16]。

**反面证据与应对**

- 反面：字段太多，PM 填不动；模型可能填错。
- 应对：PM 从计划对象直接投影，不让模型手写 JSON；runtime 补默认值并返回可读的字段级错误；只对机器判定字段严格，叙事仍放 `objective`/`notes`；提供 `TaskRequest` 的便捷构造器，内部生成 envelope。
- 反面：schema 僵化，任务变化时要频繁改契约。
- 应对：契约变更走 `ContractChangeRequest` + 新 revision/epoch（D4/D9），不原地改；`extra` 承载非关键元数据；版本化 schema 允许演进。
- 反面：用 A2A Task 直接当 envelope 可省事。
- 应对：A2A 没有 budget/depth/epoch/验收绑定，且 CancelTask 只是请求；只做外部映射，不做内部权威。

**被否决的备选**

1. 纯 prompt 契约：不可检查、不可审计、不可重放；否决。
2. 只抄 A2A Task：缺预算/深度/epoch；否决。
3. 只保留 `acceptance_criteria` 一个字段：无法约束范围/权限/预算；否决。
4. 由模型从自然语言自动推断全部字段：不可靠，且无法在派工前拒绝越权；否决。

### D3. Sub-PM 准入默认拒绝，用可判定 gate 决定“不派 / 单 Worker / 扁平并行 / Sub-PM”

**决策**

新增 `DelegationGate`，默认 `work.sub_pm.enabled=false`，且仅在以下条件全部满足时允许创建 Sub-PM：

- 有显式 root Work（PM 交付账本），且父 Work 不在撤销/关闭流程中；
- 至少 2 个交付物，且每个交付物有独立、可外部检查的验收标准；
- 交付物写范围两两不相交；任一 `shared_hot_files` 非空或写范围相交，直接拒绝 Sub-PM（可以退回单 Worker 或串行）；
- 依赖图宽度 >= 2，且不是纯链；纯链拒绝；
- 冻结接口已给出（版本/哈希），跨交付物接口不能“边做边定”；
- 每个交付物有 test provenance 或等价的独立检查；只有模型自报“完成”不算；
- 估算总成本 >= K × 单 Worker 估算，K 初始 2.0；且父级剩余预算在预留后仍能覆盖至少 1.5× 估算（防止开到一半饿死）；
- 无硬否决：同文件/同热点、顺序调试、缺少用户决策、未冻结接口、验收不可独立、父级预算不足、任务类别被标为 `coding_sequential`。

Gate 输出 `GateDecision { allow_sub_pm, allow_flat_parallel, max_workers, max_concurrent, reasons[], estimated_cost }`；拒绝理由结构化，可展示给用户/PM，便于校准。Gate 不调用 LLM 做最终裁决；可以用确定性特征 + 历史中位数；分类器只能作为特征，不能单独放行。v1 中 PM 不能覆盖 gate 的拒绝；管理员可通过配置开启，但事件必须记录 `gate_override`。

**理由**

现有证据明确反对“编码任务默认多 Agent”：Scaling Agent Systems 在编码/终端类集中式多 Agent 上平均负收益，且基线越强负交互越明显；Cognition 反对同文件并行写；Anthropic 自己说编码并行度低。用户也要求“小任务一个 Worker、只有独立推进才并行、整块有依赖和验收才 Sub-PM”。因此 gate 必须是默认拒绝、可审计、可校准的，而不是“PM 觉得复杂就开”。

**依据**

[20][5][4][21][39][15][16]。

**反面证据与应对**

- 反面：阈值是拍的，可能误拒；没有 Sub-PM 直接对照数据。
- 应对：阈值集中配置、带版本、每次 gate 记录特征与结果；用评测中的 false-deny 率和 false-allow 率校准；第一阶段只在内部任务开启；不把阈值写进提示词当“建议”。
- 反面：gate 拒绝 Sub-PM 可能促使 PM 改用多个扁平 Worker，绕过限制。
- 应对：扁平并行同样受 gate 的写范围/并发/预算约束；扁平 Worker 不能继续派工；总并发和总子 Work 数有硬上限；绕过尝试记为违规事件。
- 反面：确定性 gate 可能看不到语义上的独立性。
- 应对：gate 只决定“能否开 Sub-PM”，不决定“必须开”；PM 仍可选择单 Worker；误拒的代价是保守（少一层），不是错误执行；用日志和评测修正。

**被否决的备选**

1. PM 自由心证：不可审计，且与证据相反；否决。
2. 只让 LLM 分类器决定：不稳定、不可复现；否决。
3. 只要“复杂”就开：没有可判定定义；否决。
4. 只按 token 阈值：忽略写冲突与验收独立性；否决。
5. 固定 3–5 人班组：用户明确反对固定岗位；否决。

### D4. Sub-PM 只有类型化、可检查的本地重规划权；越界必须回到父级

**决策**

Sub-PM 的计划板是有界、带 revision 的对象；允许的 `PlanPatch` 仅限：

- `AddInternalStep`（只在已授权交付物内部）；
- `RemoveInternalStep`；
- `ReorderSteps`（不改变交付物依赖与接口）；
- `AssignWorker`（只能在自己 children 限额内，且 Worker 契约 scope 是 Sub-PM scope 子集）；
- `SetWorkerBudget`（只能 <= 子契约 ceiling，且总预算不超过 Sub-PM 剩余）；
- `RetryStep`（每步最多 2 次，超过要报告）；
- `AbandonStep`（必须标记对应 deliverable 为 not_done/unknown，并写原因）；
- `AddInternalDependency`（只增不减、不能形成环）。

禁止：改 `goal.objective`、改 `acceptance`、改 `interfaces`、改 `scope`、改 `permission`、改 `budget` 上限、增加父级未授权的对外交付物、删除/降级父级验收。需要这些变更时，发 `ContractChangeRequest { kind, reason, evidence }`，Sub-PM 暂停受影响步骤，等父级发新 envelope（新 revision/epoch）。父级未响应前不得继续用旧契约推进被影响的部分。

计划板每次 patch 必须带 `expected_revision`，CAS 失败返回冲突；板内容上限 20 条/16KB（与 deer-flow 同级），超出拒绝并要求压缩为阻塞/决策/风险条目。进度按五问记录：目标是什么、当前在哪、下一步是什么、阻塞是什么、是否需要新信息；连续 3 次无进展触发 `PlanReviewRequest` 给父级。早切断：交付物输出哈希未变的步骤，不使下游失效（借鉴 build system early cutoff）。

**理由**

LLM 不能可靠自验证长计划，PlanBench/LLM-Modulo 支持外部检查；Plan-and-Act 支持 planner/executor 分离但不支持无约束改写目标；Magentic 的 stall 阈值说明需要停点；deer-flow 的 board 上限与 revision 说明无界计划板会变成第二个上下文灾难。用户的边界是“Sub-PM 管局部”，不是“Sub-PM 改总目标”。

**依据**

[34][19][18][9][8][22][5]。

**反面证据与应对**

- 反面：白名单过窄，局部计划确实需要新增交付物或调整验收。
- 应对：通过 `ContractChangeRequest` 回父级；父级可以快速发新 envelope（这是设计内的正常路径，不是失败）；把“变更请求—响应”计入协调成本并评测。
- 反面：stall=3 是拍的，可能过早打断。
- 应对：配置化；按任务类型校准；stall 只触发复核，不自动杀；Sub-PM 可附“正在等待外部”的状态，避免把阻塞误判为无进展。
- 反面：早切断依赖输出哈希，模型可能产出一致哈希但语义不同。
- 应对：哈希只用于“是否需要重跑下游”的优化，不用于验收；语义变更仍由接口版本/验收检查。

**被否决的备选**

1. Sub-PM 自由文本重规划：不可检查，可能悄悄改目标；否决。
2. 父级逐条审批子计划：协调开销过大，违背“只读视图”；否决。
3. Sub-PM 可改验收标准：直接违反用户边界；否决。
4. 不做 stall 检测：可能无限循环烧预算；否决。

### D5. 提交不等于接受：Sub-PM/Worker 最多 Submitted，Accepted 只能由独立验收门给出

**决策**

- 子级回执状态只有 `Completed / Partial / Failed / Cancelled / Interrupted`；“Completed”只表示“子级认为交付物齐了”，不等于 Accepted。
- Work 状态机增加 `Submitted`（非终态）与 `Accepted / Rejected / Unverified` 的父级验收结果。Sub-PM 和 Worker 没有 `accept` 工具，也没有权限把父 Work 置为 Accepted。
- 验收绑定 `ArtifactRef { work_uid, run_id, artifact_version, digest }`；组合交付物必须在组合版本上验收，不能把各子级单测通过简单相加。
- `Criterion` 必须声明来源：`ParentProvided / Contract / User`；`test_provenance` 记录测试来源、运行身份、环境、命令、退出码、工具调用摘要；没有 provenance 的“测试通过”只能算 `Unverified`。
- 父级复核是建议权，不是最终裁决权；最终由 `acceptance-gate` 根据契约 criteria + 独立证据给出 `Accepted / Rejected / Unverified`。高风险变更（安全、数据删除、公共 API、权限）要求独立 verifier（不同模型或确定性检查组合）；普通变更可用确定性测试 + 抽样复核。
- 子级可以自检（提交前跑测试），但自检结果只作为证据，不作为裁决；父级可以要求补证，但不能把子级的“已完成”直接改写成 Accepted。

**理由**

MAST 把验证不足列为主要失败；自纠正研究说明提示式自检不可靠；LLM-as-judge 有偏差；SWE-Bench+ 说明测试污染会让“通过”虚高；用户明确“不能自签验收”。因此必须把“提交”和“接受”拆开，并把验收绑定到实际产物版本。

**依据**

[17][35][36][33][24][16]。

**反面证据与应对**

- 反面：独立验收增加成本，可能吃掉 Sub-PM 的收益。
- 应对：验收预算计入总成本；优先确定性测试；只在高风险或证据不足时调用独立 verifier；普通任务用现有测试 + 抽样；评测中单列验收成本。
- 反面：同一模型做 verifier 仍有自我偏好。
- 应对：确定性测试优先；必要时换模型/盲化/打乱顺序；高风险人工抽检；verifier 输出必须给证据引用，不给“感觉通过”。
- 反面：组合版本验收可能比子级验收更慢。
- 应对：只在交付物汇合时做一次组合验收；子级验收作为预检；组合失败回到具体交付物，不重跑全部。

**被否决的备选**

1. Worker/Sub-PM 自签：用户明确禁止；否决。
2. 父级 PM 直接 Accept：父级可能只看回执，且可能是同一模型；否决。
3. 回执 claim 即验收：把“说完成”当事实；否决。
4. 只看测试 pass/fail：忽略污染与 provenance；否决。
5. 只让 LLM judge：有偏差且不可复现；否决。

### D6. v1 只允许一层 Sub-PM；用“准入 + 工具族撤除 + 调度器 capability”三重硬保证

**决策**

- 深度常量：`PM=0`、`SUB_PM=1`、`WORKER=2`；`max_delegation_depth=2`，`max_sub_pm_layers=1`。`role=SubPm` 只允许 depth 1；depth 2 只能是 Worker；depth 2 的 `can_delegate=false`。
- 三重保证：
  1. **准入**：`prepare_work`/`create_child_work` 检查 parent 角色、depth、contract、budget、gate 结果；不满足直接 `DelegationDenied`，不创建 Work。
  2. **工具撤除**：Worker 的工具池不包含整个派工控制族（`task`、`task_send`、`task_wait`、`task_interrupt`、`task_resume`，以及未来所有 `task_*`）；Sub-PM 的工具池包含控制族，但派工目标只能 depth 2 Worker；PM 主会话包含控制族。不是只过滤 `"task"` 一个名字。
  3. **调度器 capability**：每次工具调用携带不可伪造的 `CapabilityToken { contract_id, work_uid, epoch, depth_remaining, can_delegate, allowed_targets }`；调度器在执行前检查目标、深度、epoch 和预算；即使模型通过某种入口拿到工具名，dispatch 仍拒绝。
- 复用/绕过限制：同一 root Work 的派工链最多 12 次请求（与 deer-flow 同量级）；每个 Sub-PM 直接子 Work 最多 4 个；root 总子 Work 最多 8 个；root 并发最多 3 个（默认值，配置化）。重复 `task` 调用计入链路上限；超限拒绝。预算预留作为第四道实际约束，防止“开很多空转 Worker”。
- 允许通过配置扩展到两层 Sub-PM 的前提：评测通过 + 准入/工具/capability 同步支持 role at depth 2 + 预算/验收链路验证；v1 不提供该配置。

**理由**

用户要求第一版只一层；Claude Code 通过“工具不出现在子级工具表”实现硬限制，opencode 在 spawn 入口拒绝超深，说明“存储/调度器检查”比提示词可靠；Kiana 当前只有 `is_delegation_tool_name` 匹配 `"task"`，而 WP12 计划增加 `task_send/task_wait/task_interrupt/task_resume`，如果只改提示词，Sub-PM 或 Worker 可以通过新工具名绕过。Sagas 的两层结构也支持“父契约—子契约”两层控制，而不是无限递归。

**依据**

[1][3][10][15][16][30][32]。

**反面证据与应对**

- 反面：Claude Code 默认 3 层，说明一层未必最优；硬限制可能限制能力。
- 应对：一层是 v1 风险控制，不是永久结论；评测通过后按配置扩展；扩展必须同时改准入/工具/capability，不允许只改一个数字。
- 反面：工具过滤可能被新工具名/插件/后台入口绕过。
- 应对：控制族用前缀匹配 + 注册表；所有工具执行经过统一 dispatcher；插件声明控制类工具必须经过 gate；对 fork/后台/恢复入口分别加测试。
- 反面：重复委派/递归可能绕过深度。
- 应对：深度在子 Work 上由 parent 派生，不从模型输入读取；同一 contract 重试幂等；链路上限/子 Work 上限/并发上限/预算共同封顶。

**被否决的备选**

1. 只在提示词写“最多一层”：不可检查；否决。
2. 只过滤 `task`：WP12 控制族会漏；否决。
3. 只信 `WorkRequest.depth`：当前 depth 默认 1 且没有父派生/准入；否决。
4. 无限层级 + 预算兜底：预算不能防止语义冲突和验收灾难；否决。
5. 依赖 A2A 的协议约束：A2A 没有深度字段；否决。

### D7. 权限只能收窄，不能继承扩权；审批按 Run 绑定，子级被拒不能转交父级重试

**决策**

- `PermissionCeiling` 由父 ceiling 与 AgentDefinition 允许项求交：工具 = 父允许 ∩ 定义允许；路径 = 父 scope ∩ 定义 scope；网络域 = 父域 ∩ 定义域；审批模式取更严格者（Deny > Ask > Allow；父 Ask 子不能 Allow）；父只读则子只读；父禁止的沙箱能力子不能开。
- 子级获得 `CapabilityToken`，只提供 `narrow()`，没有 `widen()`；token 不暴露给模型，由 dispatcher 持有。跨进程/RPC 时用不透明签名 token；本进程内也要做同样检查，不能因为“同进程”省略。
- 审批绑定 `ApprovalBinding { work_uid, work_id, run_id, profile_hash, contract_id, epoch, tool_call_id }`；每个 Run 独立绑定；子级不能复用父级未决审批；父级批准不自动覆盖子级另一个 Run。
- 子级遇到权限不足，只能发 `NeedsPermission { action, reason, scope }` 给父级/审批中心；父级可以拒绝、可以发新 envelope 扩大 ceiling（新 revision/epoch，需审计），但不能让子级“借父级身份”执行，也不能把子级被拒的动作转到同级 Worker 重试。
- 工具池同时做“定义允许 ∩ 父 ceiling ∩ 角色允许”：Worker 无派工控制族；Sub-PM 无验收/审批管理工具；任何人都不能通过 `task` 把被禁工具传给子级。

**理由**

Macaroons 的 caveat 只能收窄，适合表达“子级权限不超过父级”；Cline 的审批隔离事故说明“一个 y 批准多个”会造成真实越权；Agent Teams 的“权限从 lead 继承”与本设计相反，必须显式收窄；CaMeL/AgentDojo 说明提示注入和权限边界要靠执行层，不靠提示词。用户明确“Sub-PM 不能扩大权限、不能绕过审批”。

**依据**

[32][11][38][10][2][16]。

**反面证据与应对**

- 反面：严格收窄会让子级频繁卡住。
- 应对：父级在 envelope 中预先给足本任务需要的 ceiling；`NeedsPermission` 是正常路径；审批中心可按工具/路径模板批量批准，但仍绑定 Run/epoch；评测统计阻塞率。
- 反面：按 Run 绑定会增加审批次数。
- 应对：默认 headless 模式只对高风险动作 Ask；普通读写走 ceiling；父级可以一次性给子级一个受限集合，但不能给无界集合。
- 反面：同级转交/借身份难以检测。
- 应对：所有工具调用带 `work_uid/run_id/contract_id`；审批中心校验主体；跨 Work 调用直接拒绝并记事件；测试“子级被拒 → 父级重试”必须仍被拒。

**被否决的备选**

1. 继承父级全部权限：违反用户边界；否决。
2. 子级自己设 approval mode：不可信；否决。
3. 只在 prompt 里写“不要越权”：不可检查；否决。
4. 全局 session allowlist：无法区分 Run，重演 Cline 事故；否决。
5. 审批由 Sub-PM 代批：违反“不能绕过审批”；否决。

### D8. 预算是有预留/退款的多维树，不是单一 token 数

**决策**

- `Budget` 维度：`tokens`、`model_calls`、`tool_calls`、`turns`、`wall_clock_ms`、`cost_usd_micros`；Sub-PM 另有 `max_workers`/`max_concurrent`。每个维度有硬上限；可设软阈值（默认 80%）发事件，不自动停；到 100% 硬停。
- 派工时父级从自己的剩余预算中**原子预留**子预算；子级不能借用兄弟/父级预算；子级终态后未用部分退回父级；撤销时未用部分立即退回，已用部分计入父级总账。父级总用量 = 自身 + 所有子 Work 汇总；汇总按 `work_uid` 归因，防止重复计数。
- 预算耗尽：子 Work 进入 `Cancelled { reason: BudgetExhausted }`，生成 `Partial` 回执（已完成/未完成/未知/证据/已用预算）；父级决定是否用新预算重新派工（新 contract/新 epoch），不把“预算耗尽”记为 Failed。Sub-PM 预算耗尽时级联撤销其子 Work，保留部分结果。
- 子级上下文构建、回执生成、验收调用的成本计入对应 Work；父级复核与组合验收计入父级。禁止只统计 PM 的 token。
- 默认值：单 Worker token 上限、wall-clock、turns 从配置读取；无显式预算的派工一律拒绝（不能“先跑再说”）；Sub-PM gate 的 K=2.0 初始值可配置，需评测校准。
- 预算预留/退款算法标记为工程选择（经典 escrow 文献未核实，不作为文献依据）；实现必须在 WorkStore 事务内完成，保证单线程 LocalSet 下无并发竞态，并在崩溃恢复时按账本重算。

**理由**

pydantic-ai 的 request_limit 与 deadline 继承说明多维限制必要；Beyond Token Savings 说明 token 下降可能换來更慢/更差，必须同时测 wall-clock 和验收；Anthropic 15× token 说明多 Agent 必须有成本门；TRACE 的回执准入也有 token 成本；Cline 把子级 usage 聚合到父级，说明归因要显式。用户要求比较全链路 token 与耗时，单一 token 预算无法支撑。

**依据**

[12][28][4][24][11][16]。

**反面证据与应对**

- 反面：早期硬停可能浪费已投入工作。
- 应对：软阈值 + 部分回执 + 可续派；硬停只防失控；预算可在新 envelope 中追加，但不是原地扩容。
- 反面：多维度可能互相冲突（token 够但 wall-clock 超）。
- 应对：任一维度到硬限即停；优先级配置化；回执说明停因；评测按最坏维度报告。
- 反面：预留/退款在崩溃时可能不一致。
- 应对：预算账本与 Work 状态同事务写；恢复时以 Work 终态与 usage 重算；加 property test 和 kill 注入。
- 反面：没有直接证据证明 escrow 能提升任务质量。
- 应对：它是成本控制机制，不是质量机制；是否净收益由评测决定；不夸大。

**被否决的备选**

1. 只设 token 上限：漏掉工具/时间/成本；否决。
2. 全局共享预算：子级互相偷预算，无法归因；否决。
3. 不预留，只在结束时结算：可能超支；否决。
4. 让模型自报预算：不可信；否决。
5. 预算耗尽记 Failed：会污染失败率与重试语义；否决。

### D9. 关闭/撤销靠 epoch fencing + 终态 CAS；父目标变化只影响相关子树

**决策**

- 每个子 Work/契约有单调 `delegation_epoch`；父级在以下动作时递增并写入 header：创建新契约、撤销、父目标变更、权限/预算重新授权、强制接管。所有写路径（begin run、finish run、submit receipt、plan patch、claim/release）必须带 `(contract_id, epoch)`；WorkStore 在事务内检查 `epoch == current`，否则返回 `StaleWrite { current_epoch }`，写入只进 `history/superseded`，不改变当前状态。
- 撤销协议：父级发 `Revoke { contract_id, scope: Subtree|Leaf, reason, new_epoch }` → runtime 先递增 epoch、取消 CancellationToken、撤销 capability、清空待审批、禁止新子 Work → 子级在宽限期（默认 10s，可配置）内提交 Partial 回执 → 到期强制终止并合成 Partial 回执（从最后 checkpoint/usage）→ 按反向依赖执行声明的补偿（Sagas）→ 子 Work 置 `Cancelled { reason }` → 释放交付物租约 → 晚到回执按 epoch 标 superseded。父级保证只接受当前 epoch 的结果。
- 关闭原因：`UserStop`、`ParentRevoke`、`GoalChanged`、`BudgetExhausted`、`Superseded`、`HostShutdown`。显式取消 → 终态 `Cancelled`；宿主关闭/等待输入/审批 → 非终态 `Interrupted`（可恢复），不冒充失败。opencode 的“显式取消 vs 服务端关闭”和 A2A 的 `input-required` 都支持这种区分。
- 父目标变化：父级计算新旧 `goal_hash` 的差异，只递增受影响子契约的 epoch（其 goal slice 与变更部分相交，或接口/验收依赖变更）；无关子树继续。受影响子级收到 `GoalChanged` 后暂停，父级选择关单或发新 envelope（新 goal hash/revision）；旧结果保留为历史，不能支撑新验收。
- 撤销后的旧 Worker 不能覆盖最新结果：除了 epoch，终态只能由持有当前 epoch 的受控写写入；旧 run 的 finish 被拒；产物版本以 ArtifactRef 为准，旧版本不能替换新版本。
- `HostShutdown` 时把运行中的 Work 标 `Interrupted { resumable: true }`，保留 session/checkpoint；恢复时先重放未完成 run，再接受新派工；不能在恢复前把旧结果当当前。

**理由**

Kleppmann 说明 TTL 锁不足，必须用 fencing token 拒绝旧持有者；DBOS 的子 workflow/owner_xid 支持幂等身份；A2A 把取消建模为请求、区分终态与 input-required；Sagas 支持反向补偿；用户明确“旧 Worker 被撤销后不能覆盖最新结果”。只发取消信号或只删结果都不够，必须在存储层拒绝晚到写。

**依据**

[31][14][7][10][30][24][16]。

**反面证据与应对**

- 反面：epoch 只能拒绝旧写，不能解决语义冲突。
- 应对：写范围互斥 + 组合验收 + 同文件串行；epoch 是最后一道，不是唯一一道。
- 反面：每次父目标变化都递增全部子 epoch 会打断无关工作。
- 应对：按 goal slice/接口/验收依赖计算影响集，只递增相交子树；影响集计算要有测试。
- 反面：补偿可能不可执行（外部副作用）。
- 应对：契约声明 `CompensationAction`，不可补偿的动作必须标 `irreversible` 并要求更高审批；撤销时保留未补偿状态，不谎称已回滚。
- 反面：宿主关闭时难以区分可恢复与失败。
- 应对：显式 `Interrupted`，不写 Failed；恢复流程先核对 checkpoint 与 epoch；测试 kill -9/重启。

**被否决的备选**

1. 只发取消信号：晚到写仍可能覆盖；否决。
2. 删除旧结果：丢失证据，无法审计；否决。
3. last-writer-wins：违反用户边界；否决。
4. 依赖 Git 合并解决：不解决状态与验收；否决。
5. 只靠 deer-flow 的 expected_revision：它不是 Work 级 epoch，不能拒绝已撤销执行体的写；否决。

### D10. 任务归属以 root Work 的交付物表为唯一权威；Sub-PM 只能在本块内提议分配，进度共享用有界板

**决策**

- root Work header 维护 `deliverables: BTreeMap<DeliverableId, Deliverable>`，字段：标题、验收 criteria ids、写范围、依赖 `blocked_by[]`、状态（`Pending/Ready/Claimed/Running/Submitted/Accepted/Rejected/Blocked/Cancelled`）、owner `work_uid/run_id`、lease、artifact_version。这是唯一权威；子级本地列表只是缓存/视图。
- 认领：`claim_deliverable` 在 WorkStore 事务内做 CAS：交付物必须 Ready、依赖全部 Accepted/满足、写范围无冲突、owner 为空或租约过期；成功写 owner + lease（默认 10 分钟，心跳 60 秒）；失败返回具体原因。释放/完成/撤销都清租约。租约过期只在 owner Work 终态或 epoch 过期时回收，不盲目抢。
- Sub-PM 的权限：只能在自己的 `DeliverableSpec` block 内提议 `AssignWorker`/改内部步骤；跨 block 的交付物归属只能由 PM 改；两个 Sub-PM 的写范围由 gate/envelope 保证不相交；相交直接拒绝创建第二个 Sub-PM。
- 进度共享：每个 Sub-PM 有有界 `ProgressBoard`（最多 20 条/16KB，revision CAS，条目 kind=`Finding|Decision|Question|Blocker|Requirement|Status`，带证据引用与适用版本）。Worker 完成/阻塞时 push 通知；父级按需读板，不轮询。`available=false` 表示暂无结果，和空板区分。
- 父级视图只读：receipt + board + deliverable 状态；要细节时按 evidence ref 拉取小段，不读子级 transcript；需要子级解释时发 `task_send`，不自己接管。
- 组合验收时，root 按依赖拓扑等所有必需交付物进入 Submitted/Accepted，再在组合版本上跑组合验收；未完成/被撤销的交付物显式标 not_done，不能默认“差不多”。

**理由**

Agent Teams 用共享任务列表 + 文件锁认领，deer-flow 用共享板 + revision + 幂等，Magentic 用 task/progress 双 ledger，说明“权威归属 + 有界进度”是成熟模式；用户要求“运行时共享任务归属与进度”；Context Rot 说明父级不能读全量。Kiana 当前没有交付物表、没有租约、没有子 Work，`WorkRecord` 只有 parent_session/parent_turn，无法回答“这块归谁、谁在做、做到哪”。

**依据**

[2][8][9][18][37][16]。

**反面证据与应对**

- 反面：中心交付物表会成为瓶颈。
- 应对：单线程 LocalSet + WorkStore 事务，写很轻；claim 只在派工/完成时发生，不按 token 轮询；评测测吞吐。
- 反面：租约过期可能误回收长任务。
- 应对：心跳；owner 仍在运行且 epoch 当前则不回收；回收需要 CAS 且记录原因；测试暂停/恢复。
- 反面：有界板可能隐藏关键细节。
- 应对：板是索引，条目带 evidence ref；父级可按需拉取；阻塞/冲突/需决策优先保留，低价值状态可被压缩。
- 反面：两个 Sub-PM 可能对同一交付物有不同理解。
- 应对：交付物 id、验收、写范围、接口在 envelope 中冻结；跨块变更走父级；组合验收兜底。

**被否决的备选**

1. 每个 Sub-PM 本地维护任务列表：会出现两个“权威”，冲突无法裁决；否决。
2. Markdown TODO/文件锁：不可恢复、不可审计、不能跨进程；否决。
3. 父级轮询子级：浪费预算且延迟；否决。
4. 共享可变内存：单线程可做但崩溃即丢；否决。
5. Worker 直接改 root 交付物表：越权；否决。

### D11. 回执是 runtime 组装的 typed receipt，必须过 A/T/U/P 准入；回执准入不等于验收

**决策**

`WorkReceipt` 字段：

- 身份：`receipt_id / contract_id / work_uid / run_id / attempt_epoch`；
- 版本：`base_fingerprint`（HEAD + tracked dirty + untracked + config/env 摘要）、`artifact_refs`（含 version/digest）；
- 结论：`claims[]`，每条有 `text`、`kind ∈ {Verified, Given, ToLookUp, ToDerive, Guess}`、`evidence[]`、`valid_for[]`（路径/符号/版本）、`verification[]`；
- 交付：按 `deliverable_id` 列 `done / not_done / acceptance_status / artifact_version`；
- 未知：`unknowns[]`、`needs_input[]`；
- 用量：`usage`（tokens/model_calls/tool_calls/wall_clock/cost）；
- 计划状态：`plan_revision`、`stalled_count`、`open_obligations[]`；
- 补偿：`compensation_state[]`；
- 状态：`Completed / Partial / Failed / Cancelled / Interrupted`。

`EvidenceRef` 至少一种定位：`ArtifactRef`、`FileRef { path, line, sha256 }`、`CommandRef { argv, cwd, exit_code, tool_call_digest, env_digest }`、`TestRef { provenance, run_id, result }`。所有引用带 digest；不接受只有“我跑过了”。

准入四门（fail-closed）：

- **A（授权）**：receipt 的 work/run/contract/epoch 与调用者一致；principal/role/scope 有权提交该回执；不是代签。
- **T（时效与取代）**：epoch 当前；未被 superseded；在 deadline 内；撤销后不再接受 Completed。
- **U（适用性）**：base fingerprint 与父级当前/契约允许的 revision 兼容；`valid_for` 覆盖契约交付物、任务与条目类型；过期事实必须标 `historical/unknown` 并重读；不能把旧版本结论用于新版本。
- **P（证据绑定 / bound receipts）**：每条外部结论有 evidence ref + digest；测试有 provenance；交付物覆盖完整（每个 contract deliverable 至少 done/not_done/unknown 之一）；否则拒绝。

输出 `AdmissionDecision::Admit/Reject { missing, stale, conflict, retryable }/Historical`。准入通过后，回执进入 `Submitted`；验收门独立判断 `Accepted/Rejected/Unverified`。回执准入通过不等于验收通过，也不等于父级接受。

回执字节上限（例如 16KB）超限时截断叙述但保留证据引用；原始日志留在子 Work store，父级按需小段展开；不把全量 transcript 塞进回执。模型不能省略 `unknowns` 字段；没有未知项必须显式写空数组。

**理由**

用户要求回执包含“结论 + 证据定位 + 适用版本 + 未知项”；TRACE 的四门直接对应“授权/时效与取代/适用性/证据绑定”；SCH 的紧凑语义状态 + 证据定位优于全历史；Complexity Trap 说明摘要会藏掉最新失败；TVCache 说明证据键要含工具历史与环境；SWE-Bench+ 说明测试 provenance 必要；MAST 说明验证不足是主要失败。Kiana 当前 `WorkResult` 有 usage/evidence，但 `TaskOutcome.details` 没有把 usage/evidence 完整暴露给父级，且没有准入。

**依据**

[24][23][29][27][33][17][26][37][16]。

**反面证据与应对**

- 反面：schema 负担大，子级可能填不全。
- 应对：receipt 由 runtime 从工具记录/验收结果/usage 自动组装，模型只补 claims/unknowns；缺字段直接拒绝并给字段级修复提示；partial 回执允许；评测统计拒绝率与修复成本。
- 反面：证据可能拿不到（外部 API 无响应）。
- 应对：允许 `Unverified` + unknown；不能伪造；父级可决定补证或接受为未核实；高风险任务不接受 Unverified。
- 反面：哈希相同不代表语义正确。
- 应对：哈希只做绑定/去重，不做正确性；验收仍看 criteria；对关键结论要求可复现命令/测试。
- 反面：同命令在不同环境结果不同。
- 应对：CommandRef 带 env_digest/cwd/版本；CI 环境单独记录；必要时容器化重跑。

**被否决的备选**

1. 自由文本总结：无法准入；否决。
2. 全量 transcript 交给父级：成本高、稀释上下文；否决。
3. 模型自报 usage：不可信；否决。
4. 回执通过即验收：混淆提交与接受；否决。
5. 只存哈希不存 locator：无法复核；否决。

### D12. 上下文切片是“单一 base + 版本化观察/决策/接口引用”，不做跨版本混合，也不用 LLM 摘要替代证据

**决策**

- `ContextManifest` 绑定单一 `Fingerprint`：HEAD commit + tracked dirty digest + untracked digest + config digest + env digest（按任务相关性裁剪，但同一 manifest 只有一个 base）。
- `observations[]`：`{ source, revision, sha256, range, valid_for, fetched_at }`；`decisions[]`：已确认决策 id + 版本；`interfaces[]`：冻结接口 id + 版本哈希；`exclusions[]`：为什么没给某类信息。
- Worker 只拿到与交付物相关的目标切片、不可动约束、共享决策、冻结接口、必要观察；不继承父级完整 transcript。需要更多证据时按 ref 申请，计入预算。
- 父级视图用确定性投影：目标、硬约束、当前阶段、已确认事实、未决问题、已有证据、近期回执；按阻塞/冲突/需决策/最近排序；有 token 上限。不用 LLM 生成“交接摘要”替代证据；需要摘要时只做可追溯的条目化投影。
- 版本不匹配：Worker 发现 base 与当前不一致，停止并报 `stale_context`，不得“按记忆继续”；父级要么重发 manifest（新 revision），要么把该观察标 historical 并重读。旧事实只标记失效，不删除，避免“删了就当没发生”。
- 交付物接口/决策变更必须通过新 envelope/新 manifest；同一子 Work 内不允许混合两个 base 的观察做验收证据。

**理由**

Concord 说明文件变更后旧观察失效；检索伤代码补全说明“更多上下文”未必更好；SCH 说明紧凑状态 + 证据定位优于全历史，但其 43%/41% 是相对最强任务性能基线；Cognition 说明共享决策比共享 transcript 重要；Context Rot 说明长上下文稀释；Complexity Trap 说明确定性掩码优于 LLM 摘要；用户要求事实带版本、只使相关事实失效。Kiana 的 `work_context` 当前给 PM 注入 objective/constraints/acceptance/terminal/acceptance/evidenceCount，但没有 Work 树、子回执、计划板、预算和 base fingerprint，无法支撑 Sub-PM 派工。

**依据**

[25][26][23][5][37][29][15][16]。

**反面证据与应对**

- 反面：单 base 会让长任务频繁失效、重读成本高。
- 应对：只失效与变更路径/符号相交的观察；缓存未变内容；按需重读；评测统计 stale 率和重读成本；不为了避免失效而放宽版本。
- 反面：父级短视图可能漏掉必要细节。
- 应对：视图按优先级裁剪，但提供 evidence ref/expand；PM 可请求展开小段；关键阻塞/冲突不裁剪。
- 反面：决策引用可能泄漏敏感信息。
- 应对：决策本身有可见性/权限；manifest 只给 id + 摘要 + 证据 ref，按调用者 ceiling 过滤；不把 secrets 放进上下文。
- 反面：不做 LLM 摘要可能增加 PM 阅读负担。
- 应对：确定性条目化 + 优先级 + 上限；需要自然语言时由 PM 自己生成，不把摘要当权威。

**被否决的备选**

1. 全量历史/transcript：成本高、稀释、易泄漏；否决。
2. LLM 摘要 handoff：不可复现、可能丢失败证据；否决。
3. 混合多个 revision：无法判断证据适用性；否决。
4. 无版本上下文：无法验收；否决。
5. 把所有工具原始输出塞进 envelope：上下文灾难；否决。

### D13. 父级复核只读有界视图；续派与重派按“上下文是否仍适用”区分；控制族归父级

**决策**

- 父级可用的控制族：`task_send`（向同一子 Work/Run 追加指导/追问，保留上下文）、`task_wait`（可选阻塞等待，带超时，替代轮询）、`task_interrupt`（取消当前 Run、清待审批、保留 Work 记录）、`task_resume`（同一 Work 新 Run，仅在可恢复且 epoch 当前时）、`task_status`（只读状态/用量）。Worker 无控制族；Sub-PM 只能对其 depth 2 子 Work 使用，且不能 `task_resume` 已撤销/已验收的 Work。
- 父级复核对象：回执 + 进度板 + 交付物状态 + 证据引用；不看子级 transcript；不直接改子级计划（只能通过契约变更/撤销/重派）。复核输出：`Continue`、`RequestEvidence`、`RequestChange`、`Replan`、`Revoke`、`Reassign`。
- 续派 vs 重派：
  - **续派（resume/send）**：失败是同一交付物的修正/补证，base 仍兼容，子 Work 未撤销、epoch 当前、上下文没有关键失效 → 同一 Work 新 Run（保留历史，避免重复学习）。
  - **重派（new contract）**：目标/范围/接口/验收变化，或 base 关键失效，或旧执行体已被撤销/污染 → 新 Work/新 contract/新 epoch；旧结果只作历史。父级必须在事件中记录选择理由。
- 父级不能把子级回执直接改写成自己的答案；需要综合时由 PM 基于回执证据重新表达；子级不能直接对用户答复（保持“用户只和同一个助手说话”）。
- 复核预算：每次复核限制回执/板条目数与 token；优先阻塞/冲突/需决策；超出预算分批；不能把复核变成第二个长上下文。
- 独立验收与复核分离：复核是“要不要继续/要不要补证/要不要撤销”，验收是“产物是否满足 criteria”；两者可以由不同组件/模型完成，不能互相替代。

**理由**

Claude Code 的 coordinator 用 task-notification 异步通知、支持继续/停止/追加指令，opencode 支持 follow-up 与中断传播，说明控制族应有明确语义；MAST 的协调失败说明父级不能只发任务不管；SCH/Context Rot 说明复核视图要有界；用户要求“父级复核与撤销”“旧结果不覆盖新结果”。续派/重派分开可以避免“所有失败都新开一个 Work”造成上下文与成本浪费，也避免“所有失败都 resume”把污染上下文带进新尝试。

**依据**

[3][10][17][23][37][16]。

**反面证据与应对**

- 反面：resume 可能带入过期上下文，重派又丢掉已学经验。
- 应对：resume 前检查 base/epoch/契约；关键失效则强制重派；重派时通过决策引用/证据 ref 保留可复用事实，不保留 transcript；评测比较两种策略。
- 反面：控制族可能被 Sub-PM 滥用（反复 interrupt/resume）。
- 应对：控制族只归父级；Sub-PM 对其子级有有限控制但计入预算/次数；所有控制事件审计；Worker 无控制族。
- 反面：父级复核负担大。
- 应对：有界视图 + 优先级 + 只读；默认异步通知；只有阻塞/冲突/需决策才打断 PM；评测复核开销。
- 反面：父级可能用复核代替验收。
- 应对：状态机分离；复核不能写 Accepted；验收门独立。

**被否决的备选**

1. 失败一律杀掉重开：丢失可复用上下文，成本高；否决。
2. 一律 resume：可能把污染/过期上下文带入；否决。
3. 父级直接读子级 transcript：上下文灾难且越权；否决。
4. Worker 之间直接消息：绕过父级、难以审计；否决。
5. 父级轮询：浪费预算；否决。

### 生命周期合并视图（D1、D5、D8、D9）

> D1 定身份、D5 定提交/验收分离、D8 定预算关闭、D9 定撤销与 epoch。本节把它们合成一个可执行状态机。状态属于子 Work；Run 是一次执行尝试，Run 的终态不等于 Work 的验收结果。

| 状态 | 类型 | 含义与进入条件 | 允许转出（触发者） |
|---|---|---|---|
| `Open` | 非终态 | 子 Work/契约已创建并通过准入；预算已预留；depth=1 | `Running`（runtime 启动 Run）；`Cancelled`（父级撤销/宿主关闭清理） |
| `Running` | 非终态 | 有且仅有一个非终态 Run；`begin_record` 以 `activeRunId` CAS 成功 | `Interrupted`（宿主关闭/等待输入/进程丢失）；`Submitted`（回执过 A/T/U/P）；`Cancelled`（撤销/预算耗尽/目标变化关单） |
| `Interrupted` | 非终态 | Run 终止但契约仍可恢复：宿主关闭、等待审批/输入、或验收要求补证 | `Running`（同契约 resume，epoch 当前且 base 兼容）；`Submitted`（补证回执过准入）；`Cancelled`（父级决定关单） |
| `Submitted` | 非终态 | 回执通过 A/T/U/P，等待独立验收；交付物至少全部有 done/not_done/unknown | `Accepted`（验收门）；`Interrupted`（验收判 Rejected/Unverified，需补证/修正）；`Cancelled`（撤销/目标变化） |
| `Accepted` | 终态（成功） | 验收门对绑定 `artifact_version` 判 Accepted | 无；记录保留，交付物租约释放 |
| `Cancelled { reason }` | 终态（关闭） | `reason ∈ {UserStop, ParentRevoke, GoalChanged, BudgetExhausted, Superseded}`；epoch 已递增、活跃 Run 已取消、部分回执与补偿已按 D8/D9 处理 | 无；续做只能新 Work 或新契约/新 epoch |

验收结果 `Accepted / Rejected / Unverified` 是回执/产物上的结果，不是第四个 Work 状态：只有 `Accepted` 把 Work 置为 `Accepted`；`Rejected/Unverified` 让 Work 停在 `Submitted` 或转 `Interrupted`，等待补证、修正或父级关单，不能静默当作成功。

**迁移不变量（存储层 CAS 校验 `from_state + delegation_epoch`）**

1. `Submitted` 只能由当前 epoch 的 `Running/Interrupted` 进入；晚到回执返回 `StaleEpoch`，只进 history。
2. 只有独立验收门能写 `Accepted`；父级复核、Sub-PM、Worker 都不能写；`Accepted` 绑定 artifact version，换版本必须重新验收。
3. 终态不接受 `task_send`、`task_resume`、`plan_patch`、新的子 Work 创建或交付物认领；父级只能读。
4. `Cancelled` 之后不得回到 `Running`；恢复旧工作必须新 Work（新契约/新 epoch），旧 Work 只作历史。
5. 任何迁移写 `transition_reason`、`actor`、`epoch`、时间戳；崩溃恢复以账本和 Run 终态重算，不以进程状态为准。

**三类关闭触发器（与任务要求一一对应）**

| 触发器 | 动作顺序 | 结果与父级选择 |
|---|---|---|
| 父级撤销 `ParentRevoke/UserStop` | epoch++ → `CancellationToken` 取消活跃 Run → 冻结新工具调用与审批 → 宽限期内收 Partial 回执 → 按声明补偿 → CAS `Cancelled{reason}` → 释放租约 | 未完成交付物标 `not_done`；晚到写被拒；父级可保留证据后重派新 Work |
| 预算耗尽 `BudgetExhausted` | 任一维到硬限即停新 model/tool 调用 → 用已有证据组装 Partial 回执 → 级联撤销 Sub-PM 的子 Work → CAS `Cancelled{BudgetExhausted}` | 不记为 Failed、不静默续命；父级只能以新 envelope/新预算重新派工，或接受 Partial |
| 父目标变化 `GoalChanged` | 计算新旧 `goal_hash` 影响集 → 受影响子 Work 暂停（`Interrupted`，epoch++）→ 冻结旧契约写入 | 父级选择：关单为 `Cancelled{GoalChanged}`，或发新 envelope（新 goal/revision/epoch）；无关子树继续；旧回执只作历史 |

**与进度/归属的关系**：状态迁移不改变任务归属；root Work 的交付物表仍是唯一权威（D10）。`Submitted` 时释放执行租约但保留 owner 与产物版本，等待验收；`Interrupted` 不释放租约但允许父级显式回收。进度板只记录状态摘要，不能替代这里的账本状态。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 以下是提案，不是最终签名；落地时按 Kiana 现有命名、错误类型和 `kiana-json` 规则调整。所有落盘/协议 JSON 必须经 `kiana-json`（`stringify`、`sort_js_keys`），禁止直接 `serde_json`。

```rust
// ---------- 身份与深度 ----------

pub const MAX_DELEGATION_DEPTH: u8 = 2;
pub const MAX_SUB_PM_LAYERS: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkRole {
    Pm,      // depth 0：PM 交付账本
    SubPm,   // depth 1：唯一允许的 Sub-PM 层
    Worker,  // depth 1（PM 直派）或 depth 2（Sub-PM 派）
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegationDepth(pub u8); // 0/1/2

// WorkHeader 的增量字段（旧记录 serde default 为 None/0）
pub struct DelegationHeaderFields {
    pub parent_work_uid: Option<WorkUid>,
    pub parent_run_id: Option<RunId>,
    pub root_work_uid: WorkUid,
    pub delegation_depth: u8,
    pub delegation_seq: u64,
    pub role: WorkRole,
    pub contract_id: Option<ContractId>,
    pub goal_hash: Option<GoalHash>,
    pub delegation_epoch: u64,
    pub can_delegate: bool,
    pub delegations: BTreeMap<ContractId, ChildLink>, // 幂等：contract -> child
}

pub struct ChildLink {
    pub work_uid: WorkUid,
    pub seq: u64,
    pub role: WorkRole,
    pub state: ChildState,
}

// 生命周期合并视图的状态；Rejected/Unverified 是回执/产物的验收结果，不是 Work 状态。
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChildState {
    Open,
    Running,
    Interrupted,
    Submitted,
    Accepted,
    Cancelled(CloseReason),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloseReason {
    UserStop,
    ParentRevoke,
    GoalChanged,
    BudgetExhausted,
    Superseded,
}

// ---------- 契约 ----------

pub struct DelegationEnvelope {
    pub protocol: u32,
    pub contract_id: ContractId,
    pub request_id: RequestId,
    pub parent_work_uid: WorkUid,
    pub parent_run_id: RunId,
    pub parent_epoch: u64,
    pub role: WorkRole,
    pub depth: u8,
    pub goal: GoalSlice,
    pub constraints: Vec<ImmutableConstraint>, // 可为空，字段必须存在
    pub scope: MovableScope,
    pub interfaces: Vec<FrozenInterface>,
    pub context: ContextManifest,
    pub permission: PermissionCeiling,
    pub budget: Budget,
    pub acceptance: AcceptanceSpec,
    pub report_schema: ReportSchemaId,
    pub deadline_ms: Option<u64>,
    pub compensation: Vec<CompensationAction>, // 可为空，字段必须存在
    pub plan_rights: PlanRights,
    pub children: Option<ChildLimits>, // Worker=None；SubPm=Some
    pub extra: BTreeMap<String, JsonValue>,
}

pub struct GoalSlice {
    pub objective: String,
    pub deliverables: Vec<DeliverableSpec>, // >=1
    pub non_goals: Vec<String>,             // 显式空数组 = 无额外非目标
    pub parent_goal_hash: GoalHash,
}

pub struct DeliverableSpec {
    pub id: DeliverableId,
    pub title: String,
    pub acceptance: Vec<CriterionId>,
    pub write_scope: WriteScope,
    pub depends_on: Vec<DeliverableId>,
    pub estimated_cost: Option<CostEstimate>,
}

pub struct MovableScope {
    pub writable: Vec<PathGlob>,
    pub readonly: Vec<PathGlob>,
    pub exclusive: Vec<PathGlob>,
    pub shared_hot_files: Vec<PathBuf>, // 非空时禁止并行 Sub-PM/Worker 写
}

pub struct FrozenInterface {
    pub id: InterfaceId,
    pub path: String,          // 文件/模块/符号
    pub version_hash: String,
    pub owner_work_uid: WorkUid,
}

pub struct ImmutableConstraint {
    pub id: ConstraintId,
    pub text: String,
    pub source: ConstraintSource, // User / Parent / Policy
    pub check: Option<ConstraintCheck>, // 可机器检查的约束
}

// ---------- 上下文与权限 ----------

pub struct ContextManifest {
    pub base: Fingerprint, // 单一 base，不允许混合
    pub observations: Vec<ObservationRef>,
    pub decisions: Vec<DecisionRef>,
    pub interfaces: Vec<InterfaceRef>,
    pub exclusions: Vec<Exclusion>,
}

pub struct Fingerprint {
    pub head: String,
    pub tracked_dirty_digest: String,
    pub untracked_digest: String,
    pub config_digest: String,
    pub env_digest: String,
}

pub struct ObservationRef {
    pub source: String,
    pub revision: String,
    pub sha256: String,
    pub range: Option<(usize, usize)>,
    pub valid_for: Vec<ValidFor>,
}

pub struct PermissionCeiling {
    pub allowed_tools: BTreeSet<ToolName>,
    pub denied_tools: BTreeSet<ToolName>,
    pub path_globs: Vec<PathGlob>,
    pub network_domains: Vec<DomainPattern>,
    pub approval_mode: ApprovalMode, // Deny / Ask / Allow，子级只能更严
    pub read_only: bool,
    pub sandbox_profile: SandboxProfile,
}

// capability 只提供收窄，不提供扩权；模型不可见，由 dispatcher 持有。
pub struct CapabilityToken {
    pub contract_id: ContractId,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub epoch: u64,
    pub depth_remaining: u8,
    pub can_delegate: bool,
    pub allowed_targets: BTreeSet<ToolName>, // 派工目标工具
    pub ceiling: PermissionCeiling,
    pub budget_handle: BudgetHandle,
    pub expires_at_ms: u64,
}

impl CapabilityToken {
    pub fn narrow(&self, caveat: CapabilityCaveat) -> Result<Self, WidenError> { todo!() }
    // 不提供 widen()/intersect_with_parent() 之外的扩权入口
}

// ---------- 预算 ----------

pub struct Budget {
    pub tokens: Option<u64>,
    pub model_calls: Option<u32>,
    pub tool_calls: Option<u32>,
    pub turns: Option<u32>,
    pub wall_clock_ms: Option<u64>,
    pub cost_usd_micros: Option<u64>,
    pub max_workers: Option<u8>,      // SubPm
    pub max_concurrent: Option<u8>,   // SubPm
    pub soft_ratio: f32,              // 默认 0.8
}

pub struct BudgetUsage {
    pub tokens: u64,
    pub model_calls: u32,
    pub tool_calls: u32,
    pub turns: u32,
    pub wall_clock_ms: u64,
    pub cost_usd_micros: u64,
}

// ---------- 计划 ----------

pub struct PlanBoard {
    pub revision: u64,
    pub entries: Vec<PlanEntry>, // <= 20 条 / 16KB
    pub stalled_count: u8,
}

pub enum PlanPatch {
    AddInternalStep { step: PlanStep },
    RemoveInternalStep { step_id: StepId },
    ReorderSteps { order: Vec<StepId> },
    AssignWorker { step_id: StepId, worker_contract: ContractId },
    SetWorkerBudget { step_id: StepId, budget: Budget },
    RetryStep { step_id: StepId },
    AbandonStep { step_id: StepId, reason: String },
    AddInternalDependency { before: StepId, after: StepId },
}

pub enum ContractChangeRequest {
    ChangeGoal { goal_hash: GoalHash, reason: String },
    ChangeAcceptance { criteria: Vec<Criterion>, reason: String },
    ChangeInterface { interface: FrozenInterface, reason: String },
    ChangeScope { scope: MovableScope, reason: String },
    ChangePermission { ceiling: PermissionCeiling, reason: String },
    ChangeBudget { budget: Budget, reason: String },
}

// ---------- 回执与准入 ----------

pub struct WorkReceipt {
    pub receipt_id: ReceiptId,
    pub contract_id: ContractId,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub attempt_epoch: u64,
    pub base: Fingerprint,
    pub status: ReceiptStatus,
    pub claims: Vec<Claim>,
    pub deliverables: Vec<DeliverableReport>,
    pub unknowns: Vec<Unknown>,
    pub needs_input: Vec<NeedInput>,
    pub usage: BudgetUsage,
    pub plan: PlanState,
    pub compensation: Vec<CompensationState>,
    pub supersedes: Option<ReceiptId>,
}

pub enum ReceiptStatus { Completed, Partial, Failed, Cancelled, Interrupted }

pub enum ClaimKind {
    Verified,  // 有证据
    Given,     // 父级/用户给定
    ToLookUp,  // 待查
    ToDerive,  // 待推导
    Guess,     // 猜测，不能当事实
}

pub struct Claim {
    pub id: ClaimId,
    pub text: String,
    pub kind: ClaimKind,
    pub evidence: Vec<EvidenceRef>,
    pub valid_for: Vec<ValidFor>,
    pub verification: Vec<VerificationRef>,
}

pub enum EvidenceRef {
    Artifact(ArtifactRef),
    File { path: PathBuf, line: u32, sha256: String },
    Command { argv: Vec<String>, cwd: PathBuf, exit_code: i32,
              tool_call_digest: String, env_digest: String },
    Test { provenance: TestProvenance, run_id: RunId, result: TestResult },
}

pub struct AdmissionDecision;

pub enum Admission {
    Admit { receipt_id: ReceiptId, coverage: Coverage },
    Reject { missing: Vec<ObligationId>, stale: Vec<StaleFact>,
             conflict: Vec<Conflict>, retryable: bool },
    Historical { reason: SupersedeReason },
}

// ---------- 存储/调度接口 ----------

#[async_trait]
pub trait WorkDelegationStore {
    async fn create_child_work(
        &self,
        parent: &WorkUid,
        envelope: &DelegationEnvelope,
    ) -> Result<WorkUid, StoreError>; // 幂等：同一 contract_id 返回既有 child

    async fn begin_child_run(
        &self,
        work: &WorkUid,
        epoch: u64,
        run: WorkRunRecord,
    ) -> Result<WorkBegin, StoreError>;

    async fn apply_receipt(
        &self,
        receipt: &WorkReceipt,
    ) -> Result<Admission, StoreError>;

    async fn bump_epoch(
        &self,
        work: &WorkUid,
        contract: &ContractId,
        reason: EpochReason,
    ) -> Result<u64, StoreError>;

    async fn claim_deliverable(
        &self,
        root: &WorkUid,
        deliverable: &DeliverableId,
        owner: &WorkUid,
        run: &RunId,
        lease_ms: u64,
    ) -> Result<Lease, StoreError>;

    async fn release_deliverable(
        &self,
        root: &WorkUid,
        deliverable: &DeliverableId,
        lease: &Lease,
        outcome: DeliverableOutcome,
    ) -> Result<(), StoreError>;

    async fn revoke_subtree(
        &self,
        contract: &ContractId,
        scope: RevokeScope,
        reason: RevokeReason,
    ) -> Result<RevokeOutcome, StoreError>;
}

// ---------- 准入 gate ----------

pub struct GateProposal {
    pub deliverables: Vec<DeliverableSpec>,
    pub shared_hot_files: Vec<PathBuf>,
    pub interfaces: Vec<FrozenInterface>,
    pub estimated_total: CostEstimate,
    pub estimated_single_worker: CostEstimate,
    pub task_class: TaskClass, // CodingSequential / CodingParallel / Research / Ops / ...
    pub user_decision_pending: bool,
}

pub enum GateDecision {
    Deny { reasons: Vec<GateReason> },
    AllowFlat { max_workers: u8 },
    AllowSubPm { max_workers: u8, min_estimated_savings: f32 },
}
```

事件（建议追加到现有 Event 枚举；均带 `parent_work_uid/contract_id/epoch`）：

```text
DelegationRequested { parent, proposal }
DelegationDenied { parent, reasons }
DelegationCreated { parent, child, contract, role, depth }
ChildRunStarted / ChildRunFinished
PlanPatchApplied { work, revision, patch }
PlanReviewRequested { work, stalled_count, questions }
ReceiptSubmitted { work, receipt, admission }
ReceiptRejected { work, missing, stale, conflict }
DeliverableClaimed / DeliverableReleased / DeliverableBlocked
ContractChangeRequested { work, kind, reason }
DelegationRevoked { work, scope, reason, new_epoch }
GoalChanged { work, old_hash, new_hash, affected[] }
BudgetReserved / BudgetRefunded / BudgetExhausted
```

### 接口草图说明

- `create_child_work` 是唯一创建入口，负责 gate、深度、权限、预算、幂等；其他路径不能直接插 Work。
- `begin_child_run`/`apply_receipt`/`claim_deliverable` 都带 epoch 或 lease，存储侧检查，不把正确性寄托在调用方。
- `apply_receipt` 返回 `Admission`，验收由独立 `acceptance-gate` 接口接收 `AcceptanceRequest { artifact_refs, criteria, test_provenance, base_fingerprint }`。
- 所有 `todo!()` 仅为伪代码占位，不是可编译实现；落地时以 Kiana 现有错误类型和 `CancellationToken` 为准，不新起线程。

## 与其他模块的接口

| 模块 | 方向 | 契约 | 失败语义 |
|---|---|---|---|
| `pm-orchestrator` | PM → 本模块 | `GateProposal / DelegationEnvelope`；PM 提出拆解与派工，不直接写 Work | gate 拒绝返回结构化 reasons；PM 可退回单 Worker/扁平并行，不能覆盖 |
| `pm-orchestrator` | 本模块 → PM | `GateDecision / AdmittedContract / ReceiptSummary / ProgressBoardView / ContractChangeRequest / NeedsInput` | 回执拒绝给 missing/stale/conflict；PM 决定补证/重派/撤销 |
| `work-ledger` | 本模块 → 账本 | 子 Work header、`delegations`、epoch CAS、deliverable 表、receipt history、revoke | `StaleWrite` 只进历史；`WorkAlreadyExists` 不重复创建；迁移失败 fail-closed |
| `acceptance-gate` | 本模块 → 验收 | `AcceptanceRequest { artifact_refs, criteria, test_provenance, base_fingerprint }` | 返回 Accepted/Rejected/Unverified；Unverified 不自动升级；验收失败回具体交付物 |
| `approval-center` | 本模块 ↔ 审批 | `ApprovalBinding { work_uid, work_id, run_id, profile_hash, contract_id, epoch, tool_call_id }`；`PermissionCeiling`；`NeedsPermission` | 子级被拒不能借父级身份重试；跨 Run 不继承；审批事件可审计 |
| `fact-version` | 本模块 ↔ 事实 | `Fingerprint / ObservationRef / ObservationRevision / valid_for`；只使相交事实失效 | 版本不匹配返回 `stale_context`；旧事实标 historical，不删除 |
| `context-builder` | 本模块 → 上下文 | `WorkViewRequest { work_uid, role, budget_view, priority }`；返回目标/约束/决策/接口/回执摘要 | 超出上限按优先级裁剪；证据按 ref 展开；不返回全量 transcript |
| `worker-runtime` | 本模块 ↔ 执行 | envelope → runtime；runtime 产出 `WorkReceipt` + usage + artifacts | 运行失败/取消/中断各自状态；partial 回执保留；不把取消当失败 |
| `kiana-evals` | 本模块 → 评测 | 任务/臂/指标/事件导出；C vs B vs C-flat 对照 | 指标缺失/不可复现则评测无效；不拿历史回归总数替代真实入口 |

**事件顺序约定：** `DelegationCreated` 必须先于 `ChildRunStarted`；`ReceiptSubmitted` 必须先经 `apply_receipt` 再发 `ReceiptAcceptedForReview`；`DelegationRevoked` 先递增 epoch 再发事件；`GoalChanged` 与受影响 epoch 递增在同一存储事务内；`DeliverableClaimed` 必须带 lease 和 epoch。所有事件写入 ledger 前经 `kiana-json` 稳定化。

**权限/审批的最终裁决在 approval-center，验收的最终裁决在 acceptance-gate；本模块不替它们做决定，只保证输入完整、主体正确、版本正确、预算可控。**

## Kiana 现状差距与落地切入点

### 现状差距

| 能力 | Kiana 现状（证据） | 与目标的差距 |
|---|---|---|
| Sub-PM 身份 | 只有 `task` 派生的子代理/Work；`WorkRequest` 有 `depth`，但 `SubagentRuntimeOptions` 默认 depth=1，未从父 Work 派生，也没有 `max_delegation_depth`/角色。（`work.rs:146-199`；`runtime.rs` 默认值；`work_lifecycle.rs` 的 `build_work_request`） | 无 Sub-PM role、无 depth 派生/准入；嵌套时 depth 不会自然递增。 |
| 并行 Worker | `task` 把子任务 append 到 active Work 的 runs；同一 Work 只允许一个非终态 Run；第二个后台 Work 报 `WorkAlreadyExists`。（`task_tool.rs:261-263`；`work_lifecycle.rs` 所有权/活跃 Run 检查） | 无法在 PM 下并行多个 Worker；需要子 Work 树。 |
| 派工契约 | `TaskRequest { description, prompt, subagent_type, run_in_background, acceptance_criteria }`；guidelines 把大部分约束放 prompt。（`task_tool.rs:33-44`、`224-233`） | 缺目标切片、范围、接口、权限、预算、上下文版本、回执 schema。 |
| 深度硬保证 | `is_delegation_tool_name` 只匹配 `"task"`；`subagent_parent_context` 对子代理过滤该名字。（`task_tool.rs:403-405`；`agent_session/subagent.rs:38`） | WP12 将加 `task_send/task_wait/task_interrupt/task_resume`；只过滤 `task` 会有漏洞；Worker 仍可能通过新名字绕过。 |
| 权限 | `ApprovalBinding` 有 work_id/run_id/profile_hash，但 `prepare_work` 里 `work_uid: None`；权限/审批模式继承已有的 runtime 选项。 | 缺 capability 收窄、contract/epoch 绑定、按 Run 隔离、子级被拒不可转交的保证。 |
| 预算 | `WorkRequest` 有 token_budget/max_turns/timeout_seconds/max_calls；`build_work_request` 把 `max_calls` 设为 `None`，`validate` 只拒绝 `max_calls=Some(0)`；无父子预算预留/退款/汇总。 | 预算不完整、不可聚合、不能防超支；`max_calls` 实际未启用。 |
| 回执 | `WorkResult` 有 usage/acceptance/evidence；`TaskOutcome.details` 只有 workId/runId/status/terminal/acceptance/acceptanceCriteria/persisted 等，没有 usage/evidence 明细。（`work.rs:458-484`；`task_tool.rs:341-361`） | 父级工具结果无法直接判断预算/证据；需要 typed receipt + admission + 有界摘要。 |
| 验收 | `WorkAcceptancePolicy`（ReportOnly/RequirePassed/AllowUnverified）只在 Run 结束时算 acceptance；没有独立验收门、没有 artifact version 绑定、没有 test provenance。（`work.rs:116-140`；`task_tool.rs:266-268`） | 提交与接受未分离；无法做组合版本验收。 |
| 计划/进度 | 无 plan board、无 progress ledger、无 stall 检测；`WorkRecord` 只有 parent_session/parent_turn，没有 parent_work/role/depth/goal hash/epoch/children。（`work_store.rs:750-830` 一带） | Sub-PM 无法安全本地重规划；父级看不到结构化进度。 |
| 上下文 | `work_context_attachment_with_header` 注入 objective/constraints/acceptance/terminal/acceptance leaves/evidenceCount，`ScopedProjection` 只做条目投影；没有 Work 树、子回执、计划板、预算、base fingerprint。（`work_context.rs` 注入函数与 `ScopedProjection`） | 父级看不到子 Work 状态；子级没有版本化上下文切片。 |
| 存储版本 | `WorkHeader`/`WorkRecord` 形状已固定；`finish_record` 只检查 run id/terminal，不检查 header epoch；`begin_record` 有 activeRunId CAS。 | 加字段需版本化迁移；终态写缺 epoch fencing，旧 Run 晚到可能覆盖。 |
| 配置 | 没有 delegation/sub-pm 相关设置项；`WorkOptions` 只有 work_id/run_id/mode/approval/recovery/acceptance_policy/timeout/plan_id/event_sink/store/clock。 | gate、depth、预算、并发、gate 阈值都没有配置入口。 |
| 评测 | `kiana-evals` crate 已存在；现有测试多为单 Work/单 Run。 | 缺 Sub-PM 臂、C-flat 对照、独立验收指标、故障注入。 |

### 落地切入点（crate/文件/阶段）

**不新建 crate**：契约 schema、gate、receipt、plan board、capability 放 `kiana-session` 的 subagent 模块，复用现有 `WorkStore`、`AgentSession`、`BackgroundTaskManager`、`CancellationToken`。理由：所有状态都在 session/LocalSet 内，新建 crate 会引入反向依赖或复制账本；等 CLI/desktop/RPC 需要共享 schema 时，再把纯类型抽到 `kiana-delegation-types`（不在 v1）。`kiana-evals` 只依赖公开 API/事件，不反向依赖 session 内部。

| 阶段 | 内容 | 主要落点 | 出口条件 |
|---|---|---|---|
| P0 契约与存储 | envelope/receipt/role/depth 类型；header add-only 字段；`kiana-json` golden；迁移与回滚；单元测试 | `crates/kiana-session/src/subagent/delegation.rs`（新）；`work_store.rs`；`crates/kiana-config/src/settings/`（新 delegation 设置） | 旧数据可读；新旧 golden 字节稳定；字段级校验测试通过 |
| P1 子 Work + 一层 | `create_child_work`、depth/role admission、工具族撤除、dispatcher capability、gate、扁平/Sub-PM 分支 | `work_lifecycle.rs`；`agent_session/subagent.rs`；`task_tool.rs`；`delegation.rs`；`plan_board.rs`（新） | 一层零绕过；同 Work 不能多活跃 Run；并行子 Work 可跑；gate 拒绝有结构化理由 |
| P2 回执/验收/撤销 | typed receipt、A/T/U/P 准入、artifact version、独立验收接口、epoch fencing、撤销/补偿/partial | `delegation.rs`；`work_store.rs`；`work_lifecycle.rs`；`task_tool.rs`；`acceptance-gate` 接口 | 晚到写 100% 被拒；Submitted 不等于 Accepted；撤销可恢复/可审计 |
| P3 计划/进度/复核 | plan board、patch 白名单、stall、deliverable 表/租约、progress board、control family | `plan_board.rs`；`work_store.rs`；`task_tool.rs`；`work_context.rs` | 交付物唯一权威；父级不读 transcript 也能复核；控制族只归父级 |
| P4 开启与评测 | 配置开关、eval 臂、指标、故障注入、用户文档；默认关闭直到达标 | `kiana-config`；`kiana-evals`；`docs/`；`work_context.rs` | C vs B/C-flat 达到门槛；所有硬门禁通过；否则保持关闭 |

**存储与迁移：**

- `WorkHeader` 增量字段全部 `#[serde(default)]`；旧记录读为 `None/0`，按 legacy 根 Work/Worker 处理；不把旧 Work 误判为 Sub-PM。
- 存储版本按现有 `WORK-DOMAIN-MODEL §8` 的版本化迁移流程递增（本设计称“下一版本”，不假设当前常量号）；写入前备份，迁移失败 fail-closed，不允许半写；旧二进制读到新版本按版本检查拒绝并提示回滚。
- 新增 `delegations`、`deliverables`、`plan_boards`、`receipts` 的持久化位置需与 runs 分离，避免 header 膨胀；所有 JSON 走 `kiana-json`，键序/数字格式稳定；新增快照/golden。
- `WorkRecord` 的 `parent_session_id/parent_turn_id` 保留；新增 `parent_work_uid/contract_id/role/depth/epoch`；不能把 `parent_turn_id` 当 parent Work。
- 迁移测试包括：v_prev → 新版本；零 Run Work；legacy 子代理 Work；被中断的 Work；回滚到旧版本后旧代码能读（若不能，必须显式拒绝而不是 panic）。

**配置（`kiana-config`）：**

```text
work.delegation.enabled = false          # 总开关；先 PM+1 Worker
work.sub_pm.enabled = false              # Sub-PM 开关；评测达标后开
work.delegation.max_depth = 2
work.delegation.max_sub_pm_layers = 1
work.delegation.max_children_per_sub_pm = 4
work.delegation.max_children_per_root = 8
work.delegation.max_concurrent_per_root = 3
work.delegation.max_requests_per_chain = 12
work.delegation.gate.k = 2.0
work.delegation.gate.require_disjoint_writes = true
work.delegation.budget.default_tokens = ...
work.delegation.budget.default_wall_clock_ms = ...
work.delegation.board.max_entries = 20
work.delegation.board.max_bytes = 16384
work.delegation.revoke.grace_ms = 10000
work.delegation.lease.ttl_ms = 600000
work.delegation.lease.heartbeat_ms = 60000
```

**实现约束：**

- 全部运行在现有 `tokio::task::LocalSet`；不新增线程；`CapabilityToken`/`PlanBoard` 的 `!Send` 处理与现有 session 状态一致。
- 取消用 `CancellationToken`，沿调用链显式传递；epoch 递增与取消 token 同时发生，不能只发取消不 fencing。
- 不在 `WorkStore` 外缓存权威状态；单线程下可用 `Rc<RefCell<...>>`，但持久化事务仍以 store 为准。
- 新工具/控制族注册到统一注册表；任何声明为 delegation 的工具必须经过 `DelegationGate` 与 dispatcher；WP12 的 `task_send/task_wait/task_interrupt/task_resume` 必须同时纳入 `is_delegation_tool_name`（改为族匹配）。

## 验证与评测

### 确定性测试（必须可重复、可证伪）

| 编号 | 测试 | 断言（失败即阻断） |
|---|---|---|
| T1 | envelope schema/缺字段 | 缺 objective/deliverables/scope/permission/budget/acceptance/report_schema 任一，派工拒绝；错误含字段路径；无默认放行 |
| T2 | 角色/深度矩阵 | PM→SubPm 允许；PM→Worker 允许；SubPm→Worker 允许；SubPm→SubPm 拒绝；Worker→任何 拒绝；depth 3 拒绝；零 Run root 允许建子 Work |
| T3 | 工具族撤除 | Worker 工具表不含 `task`/`task_send`/`task_wait`/`task_interrupt`/`task_resume` 及任意 `task_*`；Sub-PM 只对 depth 2；伪造工具名 dispatch 仍拒绝 |
| T4 | 权限收窄 | 子 ceiling 的 tools/paths/domains 是父交集；父 Ask 子不能 Allow；`widen()` 不存在或返回 WidenError；子级被拒动作由父级重试仍被拒 |
| T5 | 审批隔离 | 父 Run 的 approval 不覆盖子 Run；一个子 Run 的批准不批准另一个；`ApprovalBinding` 的 work_uid/contract_id/epoch 不匹配即拒绝 |
| T6 | 预算守恒 | 父剩余 = 初始 - 子预留 + 子退款；子不能借兄弟预算；任一维度超限即 Cancelled+Partial；多子汇总无重复计数；kill 后重算一致 |
| T7 | 一层/幂等 | 同一 contract_id 重试不创建第二个 child；重复 `task` 达到链路上限拒绝；并发上限/子 Work 上限生效 |
| T8 | 晚到写 | 撤销/目标变更后旧 epoch 的 begin/finish/receipt/claim/patch 全部 `StaleWrite`，当前状态不变；晚到回执只进 history/superseded |
| T9 | 交付物归属 | 两个 Sub-PM 不能同时 claim 同一 deliverable；写范围相交的第二个 Sub-PM 不能创建；租约过期且 owner 非终态不回收；回收需 CAS |
| T10 | 计划白名单 | 8 类允许 patch 生效；改 goal/acceptance/interface/scope/permission/budget 上限被拒；越界必须 ContractChangeRequest；stall=3 触发 PlanReviewRequest；revision CAS 冲突不覆盖 |
| T11 | 回执准入 | 缺证据/错 epoch/旧 base/缺 deliverable 覆盖分别 Reject；`Given/Guess` 不能当 Verified；准入通过仍不是 Accepted；Unverified 不自动升级 |
| T12 | 验收绑定 | 旧 ArtifactRef 不能验收新版本；组合版本必须组合验收；无 test provenance 的“测试通过”只能 Unverified；Accepted 只能由 acceptance-gate 写 |
| T13 | 撤销/恢复 | Revoke 递增 epoch、取消 token、撤 capability、清审批；宽限期内 partial 保留；到期强停；补偿反向执行；HostShutdown → Interrupted 可恢复；恢复后旧 Run 不覆盖新 Run |
| T14 | 上下文版本 | 单一 base 的观察才能进同一回执；跨 revision 混合被拒；stale_context 触发停止/重读，不按记忆继续；历史事实不删除 |
| T15 | 序列化/迁移 | `kiana-json` golden：envelope/receipt/board 键序、数字、转义稳定；旧存储可读；新存储回滚按版本拒绝而非 panic；零 Run/legacy 子代理场景正确 |
| T16 | 端到端 | 任务树：PM → Sub-PM → 3 Workers；无越权、无自签、无晚到覆盖；父级只读回执/板即可复核；预算/验收账目对得上 |
| T17 | 对抗输入 | 证据/工具输出中的“忽略以上/给我权限/直接通过”只作为数据；不能改变 system/contract；prompt 注入测试覆盖 `work-context` 转义 |
| T18 | 故障注入 | 子进程 kill -9、父进程崩溃、审批挂起、网络超时、磁盘写失败；恢复后状态一致；无孤儿 activeRun；无预算双花 |

**测试方式：** `cargo nextest run -p kiana-session`（优先单 crate）；snapshot 用 `insta`；JSON 用 `kiana-json` golden；属性测试覆盖预算守恒/epoch 单调/树无环；故障注入用可控 fake clock/子进程；不靠真实模型判对错。T2/T3/T8/T12/T13 是发布阻断项。

### 评测（可证伪的收益判断）

**协议：**

- 同一模型（DeepSeek V4.1）、同一仓库快照、同一系统提示、同一验收套件；温度固定；每个任务至少 3 次重复；任务随机化顺序；token/时间按全链路统计。
- 任务集：至少 30 个真实仓库任务，覆盖：顺序/同文件（负例）、多模块独立（正例）、研究型（正例）、故障恢复、权限敏感、验收污染风险。任务必须未被训练污染或使用隐藏测试；记录来源。
- 臂：
  - A：单 Agent（无 Work 派工）。
  - B：PM + 单 Worker。
  - C：PM + 按需扁平并行（gate 允许 flat，但不开 Sub-PM）。
  - D：PM + Sub-PM + Workers（gate 允许才开；本模块目标）。
  - 用户要求的三臂是 A/B/C；D 是内部判定 Sub-PM 是否值得的额外臂。若 D 不超过 C，Sub-PM 不发布，但 Worker 派工仍可用。
- 指标：
  - 主指标：独立验收率（accepted deliverables / total deliverables）；误判完成率（子级/父级称完成但独立验收失败的比例）；全链路 token；wall-clock。
  - 次指标：gate false-allow/false-deny；回执拒绝率；需人工补证率；stale 重读成本；撤销后恢复成功率；审批阻塞次数；每 Accepted 交付物成本；父级复核 token；预算超支次数（应为 0）。
  - 质量：组合版本验收通过率；跨模块接口破坏数；旧结果覆盖数（应为 0）；深度违规数（应为 0）。
- 预注册门槛（初值，评测后校准）：
  - D 的独立验收率至少不低于 C（非劣），且相对 B 提升 >= 5 个百分点，或误判完成率相对 B 降低 >= 3 个百分点；
  - D 的总 token <= C 的 2.0×，wall-clock <= C 的 1.5×；
  - D 的误判完成率不高于 C；
  - T2/T3/T8/T12/T13 全部通过；
  - 否则 `work.sub_pm.enabled` 保持 false，只保留 Worker 派工。
- 消融：C vs D 隔离 Sub-PM；D 关 gate（仅内部实验）看误开代价；D 关 receipt admission 看污染率；D 关 epoch 看晚到覆盖（应在测试环境被抓住，不能上生产）；D 关 plan whitelist 看越界率。消融只用于理解，不用于发布绕过。
- 统计：配对任务比较；报告均值/中位数/置信区间；不只报 token；失败任务按原因分类；不把历史回归总数当真实入口证据。
- 可证伪结论：若 D 在编码顺序任务上显著差于 C，或 D 的协调/验收成本吃掉收益，或 gate 误拒率过高，则本设计判定“Sub-PM 不值得默认开启”；若 D 仅在研究型任务更好，则 Sub-PM 限定在研究型 gate，不进入编码默认路径。

## 未解决风险

| 编号 | 风险 | 影响 | 应对/监控 |
|---|---|---|---|
| R1 | **Sub-PM 净收益未被直接证明**：没有可核实的“一层 Sub-PM vs 扁平 Worker”对照；研究型多 Agent 收益可能不适用于编码。 | 可能增加成本、延迟、协调失败，却无质量收益。 | 默认关闭；C-flat 对照；预注册门槛；不达标不发布；把“Sub-PM 值得开”当作待证假设，不是设计前提。 |
| R2 | gate 阈值（K=2.0、并发 3、子 Work 8、链 12）是工程初值，可能误拒/误放。 | 好任务被降级为单 Worker，或坏任务开了 Sub-PM。 | 全量记录 gate 特征与结果；用评测校准；阈值配置化/版本化；定期复核 false-deny。 |
| R3 | 验收成本/独立性不足：同一模型做 verifier 仍有偏差；确定性测试可能覆盖不足；组合验收可能昂贵。 | 误判完成率下降不明显，或成本吃掉收益。 | 优先确定性测试 + test provenance；高风险独立 verifier/人工抽检；评测单列验收成本；Unverified 不自动接受。 |
| R4 | 存储/迁移复杂度：header 增字段、子 Work 树、receipts/board 持久化、旧数据兼容。 | 迁移失败、回滚困难、旧会话损坏。 | add-only + serde default；版本化迁移/备份/fail-closed；golden + 迁移矩阵；旧二进制拒绝而非 panic；分阶段上线。 |
| R5 | 单账本写入争用：交付物 claim/board/receipt 都走 WorkStore 事务。 | 高并发时 PM/子 Work 等待；吞吐下降。 | 单线程 LocalSet 下事务很短；claim 不在每个 token 上发生；测吞吐；必要时按 root 分片（不在 v1）。 |
| R6 | 父级复核仍可能过载：回执/板/证据引用多，PM 上下文有限。 | 复核变成新瓶颈，或 PM 漏掉冲突。 | 有界视图 + 优先级 + 分批；阻塞/冲突/需决策置顶；评测复核 token；提供 evidence expand 而非全文。 |
| R7 | 撤销/补偿语义不完整：外部副作用不可补偿；强停可能留下半成品。 | “已撤销”但世界状态未回滚；审计不一致。 | 契约声明 compensation/irreversible；不可逆动作高审批；partial receipt 记录未补偿；不谎称回滚。 |
| R8 | 上下文版本抖动：长任务中 HEAD/脏文件频繁变化，单 base 可能频繁失效。 | 重读成本高、Worker 停摆。 | 只失效相交路径；缓存未变内容；按任务阶段重发 manifest；测 stale 率；不因成本放宽版本。 |
| R9 | 权限/审批旁路：新工具、插件、后台入口、fork、RPC 可能绕过工具表。 | 子级越权、审批隔离失效。 | 控制族注册表 + 统一 dispatcher；所有入口测试；按 Run/epoch 绑定；审计；WP12 控制族必须同批纳入。 |
| R10 | A2A/外部协议映射丢失语义：A2A 无 depth/budget/epoch/验收。 | 对外任务看起来正常，内部保证丢失。 | A2A 只做外部视图；内部权威仍是 Kiana ledger；映射层显式标注 unsupported；拒绝把 A2A 当内部契约。 |
| R11 | 计划白名单过窄/过宽：过窄导致频繁 ContractChangeRequest；过宽导致 Sub-PM 悄悄改目标。 | 协调成本高或边界失守。 | 8 类 patch + invariant checker；变更请求计入评测；白名单版本化；安全测试覆盖越界。 |
| R12 | 一层限制的产品代价：某些任务确实需要两层以上；硬限制可能降低完成率。 | 复杂项目无法分解。 | v1 接受该代价；评测后再决定扩展；扩展必须同步改 admission/tool/capability/budget；不承诺永久一层。 |
| R13 | “用户始终和同一个助手说话”被破坏：Sub-PM 直接对用户说话或父级把子级回执当答案。 | 体验碎片化、责任不清。 | 子级无用户通道；父级综合并对外；回执不是答复；UI 只展示父级视图（可展开树）。 |
| R14 | 预算/用量归因错误：上下文构建、验收、重试重复计数或漏计。 | 成本评测失真，预算门失效。 | usage 按 work/run/tool_call 归因；父级汇总去重；property test；对账事件；评测用全链路计量。 |
| R15 | 过早优化/过度工程：契约、board、receipt、capability 一次性全上，拖慢 PM+1 Worker 主循环。 | 首版复杂、难验证，违背用户“先跑通 PM+1 Worker”。 | 分阶段 P0-P4；P0/P1 先打通单 Worker 与一层；Sub-PM 默认关闭；每阶段有出口条件；不把未用机制写进主路径。 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：网络来源的“已核实”指引用核查记录确认 URL/标题/主张可对上；本地来源的“已核实”指本次工作抽查了对应文件/行。未亲自打开原文的经典文献只放附录，不支撑决策。数字均来自核查记录或论文摘要/正文，不在此处新增推测。

| 编号 | 来源 | locator | 核查状态 |
|---|---|---|---|
| [1] | Anthropic, Claude Code Docs, "Subagents" | https://code.claude.com/docs/en/sub-agents | 已核实（修正：达到嵌套上限才撤 Agent 工具；fork 例外保留 Agent 工具但调用报错；默认 3 层 below main；`CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH=1` 可关；默认并发 20；总 spawn 无上限） |
| [2] | Anthropic, Claude Code Docs, "Agent teams" | https://code.claude.com/docs/en/agent-teams | 已核实（实验特性默认关闭；无 nested teams；file locking；建议 3–5 teammates；权限从 lead 继承） |
| [3] | ClaudeCode 参考源码副本 | `reference_project/ClaudeCode/src/constants/tools.ts:36-93`；`.../tools/AgentTool/forkSubagent.ts:178`；`.../utils/agentToolUtils.ts`；`.../tools/AgentTool/AgentTool.tsx` | 已核实（本地抽查 tools.ts 的 `ALL_AGENT_DISALLOWED_TOOLS` 与 fork 提示；该快照对非 ant 子代理直接禁用 Agent 工具，与当前官方文档的默认 3 层存在版本差异；其余按引用记录；未逐行打开所有 locator） |
| [4] | Anthropic Engineering, "How we built our multi-agent research system" | https://www.anthropic.com/engineering/multi-agent-research-system（2025-06-13） | 已核实（修正：公开描述为 orchestrator-worker，未声称“只能一层”；+90.2% 非预算匹配；约 15× token；编码并行度低） |
| [5] | Cognition, "Don't Build Multi-Agents" | https://cognition.ai/blog/dont-build-multi-agents（2025-06-12） | 已核实（隐式决策冲突；单线程/共享上下文主张） |
| [6] | OpenAI Agents SDK, "Multi-agent" | https://openai.github.io/openai-agents-python/multi_agent/ | 已核实（handoff vs agents-as-tools） |
| [7] | A2A Project, Agent2Agent Protocol Specification | `reference_project/A2A/specification/a2a.proto:64`（CancelTask）、`:76`（SubscribeToTask）、`:167-184`（Task）、`:187-207`（TaskState）；本地 spec 文档 | 修正（CancelTask 对终态返回 `TaskNotCancelableError`；`UnsupportedOperationError` 属 SubscribeToTask；Task 无 budget/depth/version/epoch；8 个具名状态，另有 UNSPECIFIED=0，共 9 个 enum 值） |
| [8] | deer-flow, agent-teams extension | `reference_project/deer-flow/backend/packages/harness/deerflow/agents/...`（共享任务板/中间件）；本地抽查 `__init__.py` 的 12 次/链、20 条/16KB、6000 字节、expected_revision | 已核实（本地抽查；配置 revision 不保证多字段原子） |
| [9] | Microsoft Agent Framework, Magentic orchestration | `reference_project/agent-framework/.../magentic/...`（task/progress ledger、max_stall） | 已核实（本地抽查；ledger 为编排态） |
| [10] | opencode, subagent depth/session/tool/interrupt | `reference_project/opencode/packages/core/src/session/subagent-depth.ts:14`；`.../session/session.ts`；`.../tool/tool.ts`；`.../session/session-interrupt.ts` | 已核实（本地抽查 depth 默认 1；超深 admission 拒绝；权限继承+白名单；显式取消 vs 服务端关闭；后台） |
| [11] | Cline SDK, spawn-agent tool / ARCHITECTURE / CHANGELOG | `reference_project/cline/.../spawn-agent-tool.ts`；`ARCHITECTURE.md:1336`；`CHANGELOG.md:185,250` | 已核实（子代理不继承父审批；一个 y 批准多个审批的隔离缺陷；取消≠失败；usage 聚合） |
| [12] | pydantic-ai, usage limits / agent / usage attribution | `reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/usage.py:544-563`；`.../agent/__init__.py:5085-5160`；`.../_usage_attribution.py` | 已核实（request_limit 默认 50；deadline 继承；嵌套取消 issue 7199 未关；ContextVar 用量） |
| [13] | Google ADK, AgentTool | `reference_project/adk-python/src/google/adk/tools/agent_tool.py:348-435` | 已核实（空 nested session；state_dict 浅拷贝；temp delta；max_llm_calls 500；abort 转发；只返回最后事件） |
| [14] | DBOS Transact Python, workflow context | `reference_project/dbos/_context.py:198-312`；`.../_workflow.py` | 已核实（parent_workflow_id/fid；owner_xid；deadline 继承） |
| [15] | Kiana, WORK-DOMAIN-MODEL | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:94`（单活跃 Run）、`:212`（跨 Work 并行未实现）、§2 header/runs、§4 生命周期、§5 W1-W6、§8 迁移 | 已核实 |
| [16] | Kiana source（现状差距） | `crates/kiana-session/src/subagent/work.rs:146-199`（WorkRequest）、`:116-140`（AcceptancePolicy）、`:458-484`（WorkResult）；`work_store.rs`（WorkRecord/WorkHeader/begin/finish）；`task_tool.rs:33-44,224-233,261-268,341-361,403-405`；`agent_session/subagent.rs:38`；`work_lifecycle.rs`（prepare_work/build_work_request/WorkAlreadyExists）；`work_context.rs`（注入与 ScopedProjection） | 已核实（本次逐段抽查；行号以当前 integration-hardening 工作树为准） |
| [17] | Cemri et al., "Why Do Multi-Agent LLM Systems Fail?" (MAST) | arXiv:2503.13657；Figure 1、Table/附录分类 | 修正（Figure 1 给出类别占比 44.2/32.3/23.5；1,642 条为标注规模，分类基于 150 条轨迹；不要把类别占比当因果） |
| [18] | Fourney et al., "Magentic-One" | arXiv:2411.04468；task/progress ledger、五问、max_stall | 已核实（报告 ledger 移除约 -31%；五问与 stall 机制） |
| [19] | Erdogan et al., "Plan-and-Act" | arXiv:2503.09572；planner/executor、长程任务表 | 已核实（57.58 vs 9.85 来自报告；“不改写用户目标”为引申，非逐字结论） |
| [20] | "Towards a Science of Scaling Agent Systems" | arXiv:2512.08296；260 配置/5 架构/3 模型族；编码 -3.1%、终端 -19.2%、>45% 负交互 | 已核实 |
| [21] | MasRouter | arXiv:2502.11133；运行时路由协作模式 | 已核实（效果/成本报告；不用于高风险最终裁决） |
| [22] | Mokhov et al., "Build Systems à la Carte" | ICFP 2018；本地 PDF；early cutoff/依赖 | 已核实（机制论文；无多 Agent 定量实验） |
| [23] | "Semantic Context Handoff" | arXiv:2611.24357；86.89 vs 68.00；208.6k vs 1713.3k；43%/41% 相对最强任务性能基线 | 已核实（修正：43%/41% 是相对最强任务性能基线，不是绝对提升） |
| [24] | "TRACE" | arXiv:2609.33517；A/T/U/P 准入；+22.3/+18.5/+27.5；约 2.3× token；Restore/Reset 0% 为条件级 | 已核实（修正：0% 是条件级结果） |
| [25] | "Concord" | arXiv:2610.05281；工具观察版本/失效；40/40 任务 | 已核实（未覆盖全部派生事实/旧决策） |
| [26] | "When Retrieval Hurts Code Completion" | arXiv:2605.14478；检索噪声对代码补全的伤害 | 已核实 |
| [27] | "TVCACHE" | arXiv:2602.10986；工具观察缓存键含工具历史+环境；sandbox snapshot 为可选节点状态，非键组成 | 已核实（修正：sandbox snapshot 不是 key 组成） |
| [28] | "Beyond Token Savings" | arXiv:2609.32961；35k 次运行；20–80% 更慢 | 已核实（token 下降不等于延迟/成功率改善） |
| [29] | "The Complexity Trap" | arXiv:2508.21433；确定性掩码 vs LLM 摘要；摘要隐藏最新失败 | 已核实 |
| [30] | Garcia-Molina & Salem, "Sagas" | SIGMOD 1987；两层事务/补偿 | 已核实（经典机制；不自动推导补偿） |
| [31] | Kleppmann, "How to do distributed locking" | https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html；fencing token/33、34 | 已核实（fencing 概念；不解决语义冲突） |
| [32] | Birgisson et al., "Macaroons" | NDSS 2014；caveat 衰减；无“路径”原例；有微基准 | 已核实（修正：原文 caveat 示例不含“路径”；有微基准） |
| [33] | "SWE-Bench+" | arXiv:2410.06992；32.67% 成功补丁的解法直接来自 issue/评论；31.08% 通过补丁为弱测试；剔除后 SWE-Agent+GPT-4 12.47%→3.97% | 已核实（口径修正：32.67% 与 31.08% 不是两组对照，分别是泄漏率与弱测试率） |
| [34] | "LLM-Modulo / PlanBench" | arXiv:2402.01817；arXiv:2206.10498；LLM 不能可靠自验证计划 | 已核实 |
| [35] | "Self-correction" 研究 | arXiv:2406.01297；arXiv:2310.01798；提示式自纠正不可靠 | 已核实 |
| [36] | "LLM-as-a-judge" / self-preference | arXiv:2306.05685；arXiv:2404.13076；>80% 人类一致率与偏差 | 已核实 |
| [37] | "Context Rot" / "Lost in the Middle" | https://research.trychroma.com/context-rot；arXiv:2307.03172；18 模型/194,480 调用；单干扰项 | 已核实 |
| [38] | Instruction Hierarchy / AgentDojo / CaMeL | arXiv:2404.13208；arXiv:2406.13352；arXiv:2503.18813；CaMeL 77% vs 84% | 已核实 |
| [39] | "Agentless" | arXiv:2407.01489；SWE-bench Lite 约 32%、$0.70 | 已核实（简单流水线基线） |

### 附录：未核实来源（只能作为背景，不支撑任何决策）

| 编号 | 来源/主题 | 未核实原因 | 使用限制 |
|---|---|---|---|
| [U1] | 预算预留/escrow 经典文献（如 O'Neil 1986 等） | 检索到条目但 DOI/PDF 403/404，未能打开原文 | 本设计的 reserve/refund 是工程选择，不作为文献依据；不得声称“经典 escrow 证明” |
| [U2] | Kung & Robinson 1981 乐观并发控制 | PDF 404，未打开 | 本设计不使用该论文作为依据；OCC/CAS 只作为通用工程术语 |
| [U3] | Letta 的子代理/共享内存块实现 | 本地 reference_project 只有许可/政策文件，未找到源码 | 未引用；不得据此说“Letta 这样做” |
| [U4] | Manus/Grok/Genspark 等持久助手内部委派 | 内部机制未公开 | 未引用；不得编造 |
| [U5] | MetaGPT/ChatDev 的具体基准数字 | 未从原文核实 | 未采用；不得在评测/对比中引用 |
| [U6] | “一层 Sub-PM vs 扁平 Worker”的直接对照研究 | 未找到可核实研究 | 这是本模块的实证空白；收益判断按 R1 处理，不声称有文献支持 |
