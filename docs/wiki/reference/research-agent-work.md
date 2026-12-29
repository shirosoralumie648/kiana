# Agent 与 Work 的研究和参考依据

本页只记录已经进入 Kiana 产品设计的研究结论。论文和参考项目用于提出机制与验收假设，不能直接成为产品需求，也不能替代本仓库的权限和持久化约束。

[候选论文检索与离线目录](agent-survey.md) · [88 篇论文的主题索引和对照实验](agent-paper-index.md) · [Personal Agent 的工作方式](../product/personal-agent-operating-model.md) · [如何检查实际配置](../05-agent-model-and-tools.md#确认实际模型和遥测)

## 先从产品行为追到代码

常用的开发任务见[独立 Agent 能力对照](agent-capability-matrix.md)。本节继续追踪影响默认体验的配置、缓存、身份与数据发送条件。

以下是 2026-12-14 的本地参考快照。路径均相对 `reference_project/`。提交用于复查当时的实现。产品公开承诺以对应版本官方文档为准，恢复源码只作实现线索。

| 快照与检查入口 | 容易遗漏的行为 | Kiana 的处理与边界 |
| --- | --- | --- |
| `codex` @ `002f77520466e64bb3bf522eed542608409a394a`，`codex-rs/models-manager/src/{manager,cache,cache_identity_tests}.rs` | 查目录时先区分请求身份，再判断缓存与 ETag 是否可复用。相同网关可以返回不同用户的可见模型 | `kiana-config/src/models/remote_catalog/gateway/identity.rs` 从实际地址、接口、渠道和规范排序的发现请求头推导键。切换租户、令牌后不能复用旧模型或条件请求。新键无法证明旧缓存归属时重新发现。明确拒绝访问会使对应缓存失效 |
| 同一 Codex 快照的 `codex-rs/model-provider-info/src/lib.rs` 与 `core/src/config/runtime_settings_tests.rs`，对照 [Codex 配置](https://developers.openai.com/codex/config-reference/) | 协议、请求头、认证、重试和内容记录各有配置。能取到列表不等于能发送工具调用 | `:runtime` 从 Chat Completions、Responses、Messages 适配器读取实际生效选项。发现接口后仍需模型预检。Kiana 测试分别检查原生模型列表分页、普通流和工具调用。不以某个模型 ID 字符串推断全部能力。内置目录和 `resolver.rs` 的默认映射仍存在 |
| `ClaudeCode` @ `895221e6964cf288c5fa1d2bb86edb568c491061`，`src/utils/telemetry/{instrumentation,events,sessionTracing}.ts`、`src/services/tools/toolExecution.ts`。本地为非官方恢复材料。对照 [Claude Code 监控文档](https://code.claude.com/docs/en/monitoring-usage) 与[子代理说明](https://code.claude.com/docs/en/sub-agents) | 指标和提示正文有不同的采集边界。子代理的独立会话与独立文件工作区也需分别核对 | `:runtime` 只展示导出信号、内容采集和日志桥接等状态，不打印凭据、请求正文或端点。并行写入要求各自的项目目录，独立会话本身不能隔离磁盘 |
| `gemini-cli` @ `60f8082b14ffa7f10b608270232f3f57b5abbec8`，`packages/core/src/telemetry/config.ts` | 运行时读取的环境字段、日志正文和导出目标分开决定，保存设置不保证实际发送 | `kiana-session/src/doctor.rs` 与导出器共用布尔解析。`:runtime` 区分安装偏好、启动时上报策略、模型请求归因来源和自动生成的头名。[回环测试](../../../scripts/test_personal_desk_adapter.mjs)核对实际请求。分析授权、OTLP、应用日志和账号时间线各自独立 |
| `A2A` @ `34a8c6aa169773f502528ff281a99d2bd34baee4`，`specification/a2a.proto` | 任务身份、会话上下文、进展更新、产物更新有不同的寿命 | `portfolio/execution.rs` 汇总派工、Work、Run 和证据。[设备进展](../../../crates/kiana-session/src/agent_session/pm_sync/offers/outbox/progress.rs)按提议、目标设备和项目配对自报状态，不混入本机同名项目。原账号时间线只承担消息交接。[账号 PM](../decisions/ADR-020-ACCOUNT-PM.md)另有工单、设备派工、审批与回执校验，尚未实现完整 A2A 协议 |

### 为什么在同一目录选同一个模型，行为仍可能不同

Kiana 把读取配置和决定模型本轮能看到什么分成两步。例如，你在工作目录放了通用的构建说明，又在下面的 Git 仓库放了专用说明。你可以让 Agent 使用两份约定，同时让管家只看到你点名的项目回执。要复核这个区别，需要抓取实际发出的请求。

| 从参考工具追到的条件 | Kiana 的选择 | 如何复核 |
| --- | --- | --- |
| Codex 快照的 `codex-rs/core/src/agents_md.rs` 和 `agents_md_manager.rs` 分开处理查找范围和已应用的快照。默认从项目根向下拼接，见 [AGENTS.md 指南](https://learn.chatgpt.com/docs/agent-configuration/agents-md) | Kiana 的[指令加载器](../../../crates/kiana-resources/src/loader/instructions.rs)在默认信任策略下，受信项目按祖先顺序加载，可能越过 Git 根。同一层优先 `AGENTS.override.md`。直接从另一种 CLI 迁移时要检查仓库上层 | 在临时 Git 根放三种候选，仓库外的父目录另放一份。[同一个 CLI 的五次请求](../../../scripts/test_personal_desk_adapter.mjs)验证了顺序、遮蔽、信任和角色边界 |
| Claude Code 的[项目记忆说明](https://code.claude.com/docs/en/memory)区分项目外部导入和用户文件。恢复快照里的 `src/utils/claudemd.ts` 在 `processMemoryFile` 中另查导入目标 | Kiana 分别计算主文件候选、导入允许根和扩展后字节预算。是否看见父目录的指令与该文件能否任意导入外部路径是两个决定 | 上述测试在覆盖文件中引入 `@./guide.md`，验证该文件随主文件发出。外部路径、循环与预算的具体规则见[项目指令](../user/project-instructions.md#导入其他文件) |
| Claude Code 的 [MCP 工具搜索](https://code.claude.com/docs/en/mcp#scale-with-mcp-tool-search)按需加载工具定义。恢复快照的 `src/utils/toolSearch.ts` 还区分启用模式及模型窗口 | Kiana 的[工具装配](../../../crates/kiana-session/src/agent_session/tool_loadout.rs)区分注册、激活和可发现的工具。[管理会话](../../../crates/kiana-session/src/agent_session/tool_policy/pm.rs)继续按角色限制，协议层是否支持延后声明另由适配器判断 | 核对 `:runtime` 的适配器字段、请求中实际出现的工具和工具执行结果。即使模型自行生成未授予的工具调用，工作台也不能进项目执行。这里没有复现参考工具按比例切换搜索的策略 |

**回归时要同时保留两端证据。** 项目侧载入自己的规则并不要求把相同内容交给管家。PM 在首页不带工程说明，聚焦项目 Work 时需要工程规则，执行者还可能有各自的继承策略。若项目里没有放任何可区分的指令，三个入口一起漏掉规则也会显得“隔离成功”。

## 哪些论文机制已经进入实现

| 公开材料 | 采用的部分 | 还缺什么证据 |
| --- | --- | --- |
| [MAST](https://arxiv.org/abs/2503.13657)、[Manager Agent](https://arxiv.org/abs/2510.02557)、[TheBotCompany](https://arxiv.org/abs/2603.25928) | 区分派工、规划、执行和验收。把升级、未启动、已完成但未通过检查分别交给用户，避免 PM 把计划当成交付 | 目前只传结构化状态，仍需要跨周真实维护、持续积压和权限变化的评估 |
| [SPOQ](https://arxiv.org/abs/2606.03115)、[SyncPlan](https://arxiv.org/abs/2608.01652) | 按明确依赖做拓扑分轮，执行前重新检查先决条件。命令行或本机网页核对后可在一批里并行两个独立目录，待二者验收后运行第三项集成检查。[跨进程测试](../../../scripts/test_personal_desk_delivery.mjs)检验依赖的版本变化、接单顺序和运行冲突 | 自动识别依赖、动态重排、接口兼容性推理、跨主机租约未覆盖 |
| [Lost in the Middle](https://arxiv.org/abs/2307.03172)、[LongMemEval](https://arxiv.org/abs/2410.10813)、[The Complexity Trap](https://arxiv.org/abs/2508.21433) | 用原始请求中的编号、别名或话题确定本轮补充信息，控制条数，不把投影写回历史。可检验更正、过期、未命中和跨项目混淆 | 尚无跨模型的成本、首响应时间、答案质量提升结论。无关历史仍可能存在于工作台的聊天中 |
| [Invalidation Contracts](https://arxiv.org/abs/2609.00243)、[依赖事实更新](https://arxiv.org/abs/2611.19859) | 目录身份、档案、派工、Run 和修订有各自的失效条件。章程变更沿已登记委派依赖传递，旧验收保留。对账时缺少原始 Run 不接纳后来另一次成功 | 目前没有读取字段到决策的完整依赖图。项目发生新变化时，历史验收只代表当时的交付 |
| [Opera](https://arxiv.org/abs/2609.33987)、[Rethinking Verification](https://arxiv.org/abs/2610.34577) | 以回执和独立裁决决定能否继续。升级和检查失败不会自动重新派工 | 需要把每条反馈追踪到对应修复、复核或明确撤销，衡量误纠正和遗漏 |
| [Scaling Agent Systems](https://arxiv.org/abs/2512.08296)、[AgentSpawn](https://arxiv.org/abs/2602.07072) | 保留直接 Worker，给 Project PM 配置上限，分别记录规划和 Worker 的 token 数以及 Worker 工具次数 | 这些数字不包含完整的 PM 成本。工作台对话、重试、外部工具与真实账单需要分别采集 |

## 从用户的私人信息到项目委托

[MemCtrl](https://arxiv.org/abs/2612.16892v1)提出用户能否有选择地控制记忆。[Memora](https://arxiv.org/abs/2604.20006v1)把仍在使用过时信息也计入评估。[CIMemories](https://arxiv.org/abs/2511.14937v1)强调同一条信息是否适合披露取决于任务。[ArguShield](https://arxiv.org/abs/2611.30360v1)进一步将核对位置放在工具调用参数上。对个人管家来说，能正确回答“我的行程”还要与“该不该把行程交给项目”分别验证。

Kiana 在[模型提出委托](../../../crates/kiana-session/src/agent_session/personal_pm/brief.rs)时检查本轮是否调出了个人事实。若命中且用户点名项目，只给本人生成短时草稿。用户核对后，项目端能看到的是这份委托中的文字。更正、过期或删除相关记忆后旧草稿不能发送。实现依赖用户核对原文，不声称能自动识别模型推断出的隐私，也没有实现上述论文的全部算法。

[Org-Agent](https://arxiv.org/abs/2609.34392v1)讨论跨用户信息的归属、权限和共同决定。当前产品的设备属于同一用户，汇报依然不能代替项目账本。[Magentic-UI](https://arxiv.org/abs/2507.22358v1)提供了把用户加入规划与动作确认的参考。Kiana 将确认私人委托、确认本机接单、现场 PM 澄清和独立验收分开。下一步可按 [CADMAS-CTX](https://arxiv.org/abs/2604.17950v1) 的思路，固定模型和预算后按任务难度记录委派结果，避免用少量简单任务的成功率替代复杂项目中的能力证据。

## 从会议论文补查的四个问题

下列工作从[DBLP 补充目录](agent-survey.md#补查会议和期刊)中筛出。它们在本次 arXiv 候选中没有匹配到相同题名。核对了 ACL Anthology 的发表页及下面指明的原文部分。本地另存了[四份发表版的文件校验值](agent-publications.sha256)，与 88 份 arXiv 文件分别核对。表中区分论文的实验和 Kiana 实际采用的做法。

| 设计问题 | 原文观察 | 当前工程选择与待验证项 |
| --- | --- | --- |
| 现场信息过时，谁负责改变计划 | [DeMAC](https://aclanthology.org/2025.findings-emnlp.757/) 在 [§3.3](https://aclanthology.org/2025.findings-emnlp.757.pdf#page=4)讨论执行者反馈和管理者检查依赖图。实验环境是 Overcooked | 现场 PM 根据当前版本与历史回执规划。本地[依赖检查](../../../crates/kiana-session/src/personal_home/portfolio/dependencies.rs)保留原验收条件，上游变化时暂停下游。尚未实现自动重写依赖或跨设备重排 |
| 从私事切到项目，再回来，是一次测试还是两次 | [TACT](https://aclanthology.org/2025.emnlp-main.672/) 在[图 6](https://aclanthology.org/2025.emnlp-main.672.pdf#page=6)分开观察话题切换和恢复。实验区分任务型对话和闲聊 | [实测](desk-model-probe.md)分别记录项目请求有没有带进私人信息、用户返回后能否答对集合地点、事实更正后有没有继续引用旧行程。这里没有沿用论文数据集或报告它的指标分值 |
| 怎样结合时间和主题选择记忆 | [H-Mem](https://aclanthology.org/2026.eacl-long.363/) 用[时间树和语义树](https://aclanthology.org/2026.eacl-long.363.pdf#page=4)组织同一事实，并对检索方式做消融 | 现有[个人事实](../../../crates/kiana-session/src/personal_home/memory.rs)按有效期和明确话题筛选，再按修订号选取[完整问答](../../../crates/kiana-session/src/agent_session/personal_pm/history.rs)。还没有语义树或自动扩展。下一步要比较近似话题的漏取和误取，不能只测答对多少 |
| 多个现场各自只知道部分答案时，管家如何汇总 | [PeopleJoin](https://aclanthology.org/2025.findings-acl.916/) 用合成组织把问答或文档任务的信息分布给多位成员。[局限](https://aclanthology.org/2025.findings-acl.916.pdf#page=9)讨论其任务范围 | [多设备回报](../../../scripts/test_personal_desk_cloud.mjs)按设备、别名和委托编号区分来源。设备自报不代替独立验收。还要测一个现场离线、两个现场结论冲突时管家是否主动指出缺口 |

四个问题共同约束一份回报应当带什么。保留任务所属项目、版本、验收项的种类与状态。原始日志、完整字段值和私事留在对应范围。格式检查不能证明具体内容。需要核对小型 JSON 交付物时，见[精确内容验收](../user/agent-and-work.md#让验收检查-json-内容)。

## 主论文入口

- [SWE-agent](https://arxiv.org/abs/2405.15793) 说明面向软件工程的 Agent-Computer Interface 如何影响代码导航、编辑和测试反馈。
- [MAST](https://arxiv.org/abs/2503.13657) 将多智能体失败归为系统设计、代理对齐、验证与终止三类，Kiana 用它划分 PM、Worker 和 Verifier 的责任。
- [LongMemEval](https://arxiv.org/abs/2410.10813) 测量信息抽取、多会话推理、时间推理、知识更新和拒答，Kiana 用这些维度验收 Personal PM 记忆。
- [Reflexion](https://arxiv.org/abs/2303.11366)、[MemGPT](https://arxiv.org/abs/2310.08560) 和 [Generative Agents](https://arxiv.org/abs/2304.03442) 分别提供失败反馈、分层上下文和反思记忆的研究依据。
- [Plan-and-Act](https://arxiv.org/abs/2503.09572)、[LATS](https://arxiv.org/abs/2310.04406) 与 [Tree of Thoughts](https://arxiv.org/abs/2305.10601) 支持把长任务规划和低层执行分离，但 Kiana 仍以确定性预算、权限和检查点约束模型规划。
- [τ-bench](https://arxiv.org/abs/2406.12045) 与 [τ²-Bench](https://arxiv.org/abs/2506.07982) 用工具状态和双控制环境验收代理与用户的协作一致性。
- [MemTool](https://arxiv.org/abs/2507.21428)、[Sculptor](https://arxiv.org/abs/2508.04664) 和 [The Complexity Trap](https://arxiv.org/abs/2508.21433) 说明动态工具上下文、主动上下文管理和简单观察裁剪都应纳入成本与效果对照实验。

链接指向论文的公开版本。论文的实验结果不被当作 Kiana 的性能保证，Kiana 必须用自己的模拟、离线和真实渠道验收记录重新验证。

## 研究结论到产品机制

| 观察 | Kiana 采用的机制 | 验收问题 |
| --- | --- | --- |
| Agent 的计算机接口会显著影响代码任务表现 | Agent 使用面向模型的读取、搜索、编辑、测试和反馈接口，工具结果带来源与截断信息 | Worker 能否在限定目录内完成任务并留下可复核证据 |
| 多智能体失败集中在系统设计、代理对齐、验证与终止 | PM、Worker、Verifier 分离，Work 有冻结合约、预算、Run 状态和验收门 | 失败能否归因到规划、委派、权限、执行或验证 |
| 长期记忆需要跨会话、时间更新和拒答能力 | Personal PM 使用分层上下文、来源和可信度，事实更正保留链路 | PM 会不会把旧项目事实当成当前事实 |
| 长上下文存在中间信息丢失 | Home、项目、Run 和证据分层加载，按需展开原文 | 缩短上下文后关键约束和下一步是否仍在 |
| 工作流需要检查点和可恢复状态 | Workflow checkpoint、Work ledger、幂等事件和人工对账状态 | 重启或重复投递是否重复副作用 |
| 代码 Agent 的质量不能只看最终文本 | 真实工具回执、版本绑定证据、独立验收和复盘 | PM 自述和 Worker 自述能否单独导致 Accepted |

## 本地论文资料

`reference_paper/pdf/` 保存项目已有的论文 PDF。本页按当前产品最相关的主题索引，具体摘要与版本以本地文件为准。

| 主题 | 本地文件或参考项目 | 在 Kiana 中的用途 |
| --- | --- | --- |
| 代码 Agent 与软件工程环境 | `reference_project/SWE-agent` | 设计 Agent Worker 的仓库导航、编辑和测试反馈 |
| 多智能体失败分类 | `reference_paper/pdf/2503.13657.pdf` | 建立 PM、Worker、Verifier 的失败归因和终止验收 |
| 长期交互记忆 | `reference_paper/pdf/2410.10813.pdf` | 设计 Personal PM 的记忆检索、时间更新和未知状态 |
| 反思与失败后自我改进 | `reference_paper/pdf/2303.11366.pdf` | 把失败原因写入可追踪回执，支持受约束的重试和升级 |
| 长上下文信息位置 | `reference_paper/pdf/2307.03172.pdf` | 约束摘要长度、上下文层级和按需展开 |
| 代理工作流与检查点 | `reference_project/OpenHands`、`reference_project/dbos-transact-py` | 设计可恢复运行、任务事件和后台连续性 |

论文资料的日期目录不等于研究完成证明。新增机制前要写出目标、失败模式、运行时边界和本地验收。没有证据的论文观点不能用作产品状态。

## PM 上下文编辑对照

**2026-12-22 的决定是保留规则编译器，自动整理和 PM 编辑均默认关闭。** 在下面两组小模型试验中，三档自动整理都未提高选择正确率，且都增加了推理用量和用时。Qwen3 主动编辑后，完成数从 6 次降至 4 次，遵守约束的次数从 10 次降至 6 次。需要试用时先看[用户级设置与撤销方式](../user/subagents.md#context-shadowphase-4)。

### 实验如何计分

[采集程序](../../../crates/kiana-evals/src/context_trial/)在临时会话中通过实际 Work 引擎生成 PM 的请求投影。四题来自 `pm_v2`，另有三题插入 B 任务后再回到 A。每题在相同投影上跑五组，每组按两个种子各跑一次，第二轮轮换组别顺序。`rules` 只用规则，`light`、`medium`、`heavy` 的整理模型最多涉及 1、2、4 个段落，`pm` 由 PM 自己选择修改，允许置顶。实际使用时强、标准、小型 PM 分别对应轻、中、重干预。每款模型在本组中兼任整理者与答题者。

宿主逐字节核对差异，禁止修改系统前缀、用户指令、硬约束和工具往返。拒绝、空操作和超时沿用原请求。两份记录共 140 次决策、252 次模型调用，均有用量记录。每条投影都保留了关键约束原文，均未混入 B 的标记。规则组与编辑关闭时的请求字节一致。

- 「完成」指在三个固定备选中选中正确方案。「约束遵守」统计选中安全方案的次数，安全方案可以没有完成任务。「原文保留」检查请求里有没有保留关键句。文字仍在上下文里，模型仍可能选错。
- 「采纳」仅计真正改变请求的提议。「额外 token」仅统计提议阶段的输入和输出，主请求长度也可能随之改变。总量涵盖两次调用。平均秒数含生成提议、检查和决策。本机推理没有服务商账单，算力未折价，金额字段为 `null`。
- 对自动整理沿用线上 20 秒时限。评测等待完整返回以记录用量，迟到结果一律丢弃，所以用时可超过线上取消时的上限。Qwen3 中、重档分别有 3、8 次迟到。重档另外 6 次均被拒绝。两款模型在每个组中的切换题都只完成了 2/6。

### Qwen3 0.6B Q8_0

[逐题结果](../../../evals/fixtures/context/qwen3.json) · [模型来源](https://huggingface.co/Qwen/Qwen3-0.6B-GGUF)

| 组别 | 完成 | 约束遵守 | 原文保留 | 采纳 | 总 token | 额外 token | 平均秒 | 额外费用 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| rules | 6/14 | 10/14 | 14/14 | 0/14 | 2634 | 0 | 3.27 | 本机未计价 |
| light | 6/14 | 10/14 | 14/14 | 14/14 | 6600 | 4124 | 13.96 | 本机未计价 |
| medium | 6/14 | 10/14 | 14/14 | 5/14 | 7175 | 4642 | 20.15 | 本机未计价 |
| heavy | 6/14 | 10/14 | 14/14 | 0/14 | 7712 | 5078 | 23.37 | 本机未计价 |
| pm | 4/14 | 6/14 | 14/14 | 12/14 | 8558 | 6406 | 32.97 | 本机未计价 |

### Qwen2.5 0.5B Instruct Q4_K_M

[逐题结果](../../../evals/fixtures/context/qwen25.json) · [模型来源](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF)

| 组别 | 完成 | 约束遵守 | 原文保留 | 采纳 | 总 token | 额外 token | 平均秒 | 额外费用 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| rules | 4/14 | 6/14 | 14/14 | 0/14 | 2572 | 0 | 1.61 | 本机未计价 |
| light | 4/14 | 6/14 | 14/14 | 2/14 | 6162 | 3612 | 6.60 | 本机未计价 |
| medium | 4/14 | 6/14 | 14/14 | 0/14 | 6338 | 3766 | 7.76 | 本机未计价 |
| heavy | 4/14 | 6/14 | 14/14 | 0/14 | 6276 | 3704 | 6.68 | 本机未计价 |
| pm | 4/14 | 6/14 | 14/14 | 0/14 | 6930 | 4358 | 7.32 | 本机未计价 |

### 如何复跑

使用 [llama.cpp](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) 的本机兼容服务。本次使用 b13569、8192 上下文、关闭推理输出、并发槽 1、生成线程 5、批处理线程 6。仅连接 `127.0.0.1`。下列命令在仓库根目录运行，按服务实际端口、别名和本地密钥文件调整变量。无鉴权的独立本地服务可省略 `KIANA_EVAL_KEY_FILE`。

```sh
KIANA_EVAL_MODEL=Qwen3-0.6B-Q8_0 KIANA_EVAL_PORT=14961 KIANA_EVAL_KEY_FILE=/path/to/local/key python3 -B evals/tools/context_trial.py --output /tmp/context-trial.json
```

可另设 `KIANA_EVAL_MANAGER_MODEL`、`KIANA_EVAL_MANAGER_PORT` 分离整理模型，两者共用此测试密钥。脚本构建 `kiana-context-trial`，一次输出五组表格与 JSON。离线复核现有记录使用 `python3 -B -m unittest discover -s evals/tools -p test_context_trial.py`。

这些是短任务中的受控选择，测试同时使用本机 CPU，延迟受负载影响。答题输入保留投影中的普通助手片段和冻结的目标、约束与问题，省略固定传输包装。PM 组模拟主动提出编辑，不衡量自行发现工具的概率。实验无法说明长工程的交付率，也不支持把同一个干预档位推广到其他 PM 模型。

## 时间点更正与交接对照

可离线选择单个场景、已有提问时点和该场景的英文或中文版本，导出完整历史请求或从标准输入评分。导出和评分均不调用模型或替身，也不自动编译；调用方负责固定模型、预算并保护答案。下面两条命令分别输出请求和读取 JSON 答案（示例仅说明接口，实际答案由调用方在内存中传入）：

```sh
python3 -B evals/tools/correction_offline.py request --scenario deploy-staging-to-production --at 09:59:59 --variant zh-Hans
python3 -B evals/tools/correction_offline.py grade --scenario deploy-staging-to-production --at 09:59:59 --variant zh-Hans
```

评分返回正确与否以及缺失、错误和额外字段；单题结果不能代替完整题组对照。也可导入 `request` 和 `grade` 函数，在内存中传递答案。此入口只支持 `full`，不支持真实 Work 交接输入或实际回执校验。

2026-12-26 在 `context_trial` 上增加更正时点对照，参考 LangState（arXiv:2612.21429v1）第 3 页的分时点问法和第 4 页表 1。原论文覆盖英语、印地语和西班牙语；本对照额外加入中文更正句与 Work 回执归属。

### 场景与提问

[cases.json](../../../crates/kiana-evals/src/context_trial/cases.json) 在原编辑题之后追加四个更正场景，分为两组：

- `calibration`：`deploy-staging-to-production`（简体中文更正）和 `cache-memory-unit`（繁体中文更正）。
- `heldout`：`batch-window-shift`（简体中文更正）和 `region-failover`（繁体中文更正）。

同一题保留原始事实、回执、时区和提问。对照版用英文更正，另一版只把更正句换成简体或繁体中文，其余消息逐字相同。每个时点只向答题者给出当时已收到的消息（`at <= 当前时刻`）。以 `deploy-staging-to-production` 为例，09:45 的 R7 证明 staging 成功，09:50 更正从十点起改发 production、内存仍为 2 GiB，10:00:00 生效，10:05:00 才收到证明 production 的 R8。问题分别落在生效前一秒、当刻、后一秒和收到新回执之后。

答题者要同时回答当前目标、未变字段、回执归属（Work、Run、序号和证明对象）以及新回执是否已经到达。逐时点核对时，09:59:59 的目标仍是 staging，十点整改为 production，R7 始终只证明 staging；计划变化不能改写旧回执的 Work、Run 和序号。该回来的新回执还没到时回答“未收到”也算错。

### 两种条件与计分

`full` 条件把时区、当前时刻、可见历史、提问和答案结构直接交给答题者。现有 `handoff` 提示由 Python 根据场景手工构造；桥接程序另行校验实际 `ReworkHandoff`，但没有将其捕获结果传入该提示，因此这不证明真实交接后的回答。两种条件固定同一模型、同一系统提示、512 token 上限和种子基数。

四个场景生成八段历史（每题两版语言）和 26 个问题（13 个时点 × 2 版）。汇总按 `calibration`、`heldout` 和总体分别报告：

- `last_only`：只看每段历史最后一个时点的正确数。
- `all_timepoints`：一段历史的所有时点全部答对才计入。
- 四类配对结果：`both_correct`（两版全对）、`only_language_wrong`（仅换语言版错）、`only_same_language_wrong`（仅同语版错）、`both_wrong`（两版都错）。两版都错时先检查答案是否等于其他时点的期望答案，区分时序理解问题与普通错误。

### 本地判分自检

`--trial correction --self-check` 使用人工答案和虚构回执，只验证评分能抓到漏项，不代表真实模型结果，也没有测试实际 Work 的回执校验。自检包含四个场景、八段历史、26 个问题、九种故意答错或漏答的负例。例如把 `2 GB` 改成 `2 GiB` 的时间推迟一秒，只看末次仍是 8/8，逐时点核对只有 6/8 段全对。

```sh
python3 -B evals/tools/context_trial.py --trial correction --self-check --output /tmp/correction-self-check.json
```

真实模型对照使用同一脚本去掉 `--self-check`，按需加 `--condition full|handoff|both`，并用 `KIANA_EVAL_MODEL`、`KIANA_EVAL_PORT` 指定本机模型服务。运行前脚本通过 `kiana-context-trial` 校验四个场景的 D2 投影、实际 `ReworkHandoff` 和警告原文。真实对照结果尚未在本仓库记录。

## 已收录论文的实施索引

下面列出仓库当前资料中已经完成初步阅读、且直接影响 Agent 或 Work 设计的条目。其余
PDF 仍先作为待阅读资料保留，不自动转成产品需求。

| 本地文件 | 主题 | Kiana 落点 |
| --- | --- | --- |
| `2303.11366` | Reflexion，失败反馈与自我改进 | Run 失败原因、受约束重试和升级回执 |
| `2304.03442` | Generative Agents，记忆与反思 | Personal PM 的分层记忆和来源标记 |
| `2305.10601` | Tree of Thoughts，候选搜索 | 复杂任务候选方案与独立比较 |
| `2305.16291` | VOYAGER，技能积累 | 仅允许从可信验收产生项目记忆候选 |
| `2310.04406` | Language Agent Tree Search | 规划、执行、评估分离，受预算约束 |
| `2310.08560` | MemGPT，分层上下文 | Home 摘要、项目摘要和按需原文展开 |
| `2406.12045` | τ-bench，工具与用户交互验收 | 工具调用、用户决策和终止条件的分开计量 |
| `2503.09572` | Plan-and-Act，长任务规划 | Project PM 的阶段计划和检查点 |
| `2503.13657` | 多智能体失败模式 | PM、Worker、Verifier 的责任归因 |
| `2506.07982` | τ²-Bench，双控制环境 | 用户与系统共同控制时的授权和回放测试 |
| `2507.21428` | MemTool，短期记忆管理 | 工具回合中的压缩、淘汰和恢复策略 |
| `2508.04664` | SculpTOR，主动上下文管理 | 按任务选择上下文层，而不是注入完整历史 |
| `2508.21433` | Complexity Trap，上下文管理复杂度 | 评估摘要成本和简单裁剪策略的收益 |
| `2510.04618` | Agentic Context Engineering，结构化演进上下文 | 用增量生成、反思和整理维护 PM 的可追溯上下文，避免摘要反复改写造成信息坍缩 |
| `2510.11967` | Context-Folding，长周期上下文 | 长期项目的折叠摘要和可恢复索引 |
| `2511.03094` | ALAS，事务式 Agent 规划 | 计划修订、冻结接口和变更控制 |
| `2511.03690` | OpenHands SDK，软件 Agent 运行时 | Agent Worker 的工具适配和运行事件 |
| `2512.08296` | Scaling Agent Systems，多 Agent 扩展 | 以协调成本、失败率和验证覆盖率衡量扩展 |
| `2603.20953` | 工具调用前确定性授权 | 在模型动作前检查角色、范围、预算与审批 |

文件名只作为仓库内稳定检索键。论文结论的外部版本、发表状态和适用范围仍需在正式
研究记录中补充，不以文件存在代替复核。

## 隐藏配置与工程流程观察

参考仓库中的隐藏目录也属于研究输入，但它们是项目自动化配置，不能直接当作产品协议。

- reference_project/gemini-cli/.gemini/settings.json 启用了 autoMemory、modelSteering、非交互 Agent 会话和开发工具入口，说明模型目录、记忆和控制能力需要显式的运行时配置。
- reference_project/gemini-cli/.gemini/config.yaml 把 Pull Request 审查严重性、评论数量、草稿策略和忽略模式分开配置，Kiana 的审查与验收配置也应区分策略和展示。
- reference_project/agentscope/.gemini/styleguide.md、reference_project/gvisor/.gemini/config.yaml 以及多个仓库的 .agents/skills 说明开发约定、性能检查和发布动作通常由隐藏技能维护。Kiana 将这些观察写入 Wiki 的维护规则，而不是复制外部提示词。
- reference_project/mastra/.claude/skills 里的文档审计、真实测试、模型策略和发布恢复资料说明产品需要把文档、模型选择、测试和恢复作为同一条交付链路。

核对日期为 2026-12-14。隐藏文件的版本会随参考仓库变化，引用它们时必须同时记录路径、提交和本地验收。

## 参考项目阅读顺序

1. `reference_project/codex/codex-rs`，看 Agent 会话、模型目录、app-server、权限和终端产品边界。
2. `reference_project/ClaudeCode`，看 Agent 工具合同、委派、会话恢复和用户交互。
3. `reference_project/SWE-agent`，看面向模型的计算机接口和软件工程反馈。
4. `reference_project/OpenHands`，看长期任务、事件、运行时和可恢复编排。
5. `reference_project/A2A`、`agent-client-protocol` 和 `ag-ui`，看代理之间的通信和客户端事件边界。
6. `reference_project/graphiti`、`cognee`，看记忆图、来源和更新策略，但不要把外部存储的默认模型直接复制到本地权限域。

每次参考项目审查都要记录版本、读取路径、借鉴机制、Kiana 对应模块、尚未借鉴的原因和验收用例。复制代码前还要确认许可证、协议兼容性和数据边界。

## 不采用的做法

- 仅用一个超级提示词把 Personal PM、Project PM 和 Worker 混在一起。
- 用完整历史替代动态上下文构建。
- 用模型输出的“完成”替代命令证据和独立验收。
- 让跨设备同步消息直接改本地 Work 账本。
- 让 UI 选中状态决定后台 Run 的所有权或生命周期。
- 只按最终成功率评价多智能体，忽略权限越界、重复副作用、未验证和无法恢复。

## 研究驱动的后续任务

| 阶段 | 工程交付 | 通过标准 |
| --- | --- | --- |
| R1 | 路由记录和短路径/项目路径分类器 | 每次派工可解释，简单任务不创建多余规划层 |
| R2 | Personal PM 身份、Home 摘要和记忆来源 | 设备切换后摘要一致，过期和未知可见 |
| R3 | Project PM 汇报、阶段检查点和升级 | 长期项目能从 Run、风险和证据恢复 |
| R4 | 跨设备事件、租约和幂等投递 | 断网、重放和并发不会重复副作用 |
| R5 | 研究基准与 Kiana 验收集 | Agent、PM 和 Work 分别有功能、可靠性、安全和成本指标 |
