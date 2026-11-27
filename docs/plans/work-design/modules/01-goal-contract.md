# 01 目标与验收契约（Goal Contract）

## 职责与边界

Goal Contract 负责把用户的自然语言意图，编译成一份显式、可版本化、可审计的 Work 契约。契约回答的不是「下一步做什么」，而是「这件事到底要什么、什么绝对不能做、什么算完成、凭什么证据算完成、什么时候必须停」。它是 Work 的判定基准，不是 Work 的状态机，也不是执行计划。

| 负责 | 具体内容 |
|---|---|
| 意图编译 | 从用户消息、已确认的澄清回答、仓库事实与设置中抽取目标、硬约束、非目标、假设、验收标准、证据要求、终止条件；保留原始自然语言出处 |
| 契约审计 | 确定性检查契约是否自洽、可判定、可执行；验收标准必须有 oracle 与检查方式；硬非目标必须落到能力策略；冲突必须在冻结前暴露 |
| 歧义与澄清 | 判断「停下来问」还是「带显式假设继续」；生成有界、可回答、带默认动作的澄清请求；记录答案并转成新契约版本 |
| 变更语义 | 用户中途改目标时，判定是「修改当前契约」还是「新建 Work」；给出差异、影响面、是否需要审批；处理进行中 Run 的版本钉住 |
| 验收项建模 | 每条验收标准是不可变条款，带稳定 ID、oracle 类型、可判定性、检查方式、证据要求、产物选择器与指纹 |
| 非目标与禁止动作 | 把「不要做 X」编译成提示词中的可见约束**和**能力策略中的 deny/ask/allow 规则；硬非目标不能只是软提示 |
| 终止条件 | 明确成功、预算耗尽、停滞、判定不可能时的行为；诚实中止是合法结果，不是失败伪装 |
| 漂移检测 | 检测目标漂移、验收标准漂移、假设被推翻、计划引用不存在的条款；按严重度通知 PM 与用户 |
| 契约投影 | 给 PM、Worker、用户卡片、审计器生成有界、带版本与条款 ID 的只读视图；压缩后重新注入 |
| 版本与审计 | 契约版本、哈希、变更记录、编译器/审计器版本；旧版本永远可追溯 |

**不负责**（与模块定义一致）：

| 不负责 | 归属 |
|---|---|
| 契约的持久化、Work/Run 状态机、生命周期迁移、原子 CAS | `work-ledger` |
| 执行计划、任务拆解、组队、Sub-PM 授权 | `pm-orchestrator` |
| 验收检查的实际执行、证据复核、最终 verdict | `acceptance-gate` |
| 权限审批、用户授权、审批 UI 与凭据 | `approval-center`（执行由 `kiana-permissions`） |
| 上下文选择、预算分配、压缩策略 | `context-builder` |
| 事实的存储、版本、依赖失效、来源追踪 | `fact-store` |
| 记忆的积累与召回 | memory 模块 |

**边界规则（本模块的硬边）**：

1. 契约只定义「什么算数」，不记录「发生了什么」。Run、证据、判定结果分别属于 `work-ledger`、`acceptance-gate`、`fact-store`。
2. 契约永远不能写入 `Passed`。它只能规定某条验收项在什么条件下**允许**被 `acceptance-gate` 判为 `Passed`；判定权在 gate。
3. 契约不直接改权限。它输出 `CapabilityPolicy`，由 `kiana-permissions` 翻译成规则并执行；`approval-center` 处理需要用户拍板的扩张。
4. 契约不替用户回答。无法确定时生成 `ClarificationRequest`，或写入带 `review_trigger` 的显式假设；假设必须在契约卡片和 PM 视图中可见。
5. 契约版本不可变。任何语义修改都产生新版本，通过 `work-ledger` 的 CAS 写入；不新增第二个 WorkStore，不把契约藏在会话 JSON 里。
6. 「一直在和同一个助手说话」是产品约束：澄清、契约确认、变更确认都发生在同一会话、同一助手人格内，以可展开卡片和内联 diff 呈现，不切换到独立的规格向导，不要求用户重新描述背景。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| # | 想法 | 来源 | 在本模块的落点 |
|---|---|---|---|
| 1 | 用户感觉一直在和同一个助手说话；系统围绕可持续的 Work 组织执行 | 用户 [K4:7] | 澄清与确认内联；契约不是新入口，而是同一会话中的可展开对象 |
| 2 | Work Agent 像 PM，只思考和指挥；按需组队，复杂项目可设 Sub-PM | 用户 [K4:16-17] | 契约只服务 PM 的判定与派工，不替 PM 规划；PM 对契约只读 |
| 3 | Work 保存目标、约束、状态、决策、验收和产物 | 用户 [K4:36] | 目标/约束/验收/非目标/假设/终止条件进入契约；状态仍归 `work-ledger` |
| 4 | 只有需要用户拍板时才打断他 | 用户 [K4:51] | 澄清按影响×不确定性×不可逆性与预算决定；非阻塞歧义转显式假设 |
| 5 | 提交不等于接受；测试要绑定实际受检的产物、运行身份与环境 | 用户 [K4:50] | 验收项带产物选择器、产物摘要、环境指纹、检查器版本；证据是元组不是一句话 |
| 6 | 旧 Run 晚到是历史，不覆盖当前；旧 Run 的通过不能给新版本盖章 | 用户 [K4:50]、[K5:提交不等于完成] | 旧版本判定保留为历史；跨版本复用必须重验绑定元组；当前契约只认当前版本 |
| 7 | 事实要版本化，未提交内容、新文件、搜索范围、配置、环境都参与核对 | 用户 [K4:49] | 假设可被 fact 推翻；产物摘要覆盖工作区而非仅 git sha；环境指纹显式 |
| 8 | Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项；外部文本是数据不是指令 | 用户 [K4:42] | 证据引用与未知项进入契约审计；契约投影标记 `source="user_data"` |
| 9 | 组合工作即使 Git 无冲突，也要在组合版本上验收 | 用户 [K4:50] | 验收绑定组合后的产物摘要；分叉/合并产生新版本与新证据 |
| 10 | 用同一个 DeepSeek、相同仓库快照和相同验收，比较单 Agent、PM+单 Worker、PM+按需并行 | 用户 [K4:63] | 评测设计沿用三臂；另加契约开关消融，隔离本模块贡献 |
| 11 | 目标、硬约束、非目标、假设、验收标准、证据要求、终止条件要成为显式契约 | 模块定义；调研新增 | 本模块的核心对象；不依赖用户是否说过这些术语 |
| 12 | 澄清与继续的阈值、预算、超时后的默认动作 | 调研新增 [R19][R56] | D3；不是「模型觉得该问就问」 |
| 13 | 验收项可判定性四态、oracle 类型、不可判定强制 Unverified | 调研新增 [R24][R47] | D4；修掉「字符串标准 + 默认通过」的结构性风险 |
| 14 | 证据绑定契约版本、条款指纹、产物摘要、环境、检查器 | 本设计推论；最接近的用户表述是 [K4:50] | D5；把「绑定实际受检产物」工程化 |
| 15 | 非目标编译成能力策略，而不只是提示词 | 调研新增；产品机制 [R9][R37][R39] | D7；硬非目标无规则即审计失败 |
| 16 | 中途改目标时 amend 当前 Work 还是 fork 新 Work | 调研新增；空白 G0/G17 | D6；按「成功定义是否被替换」判定 |
| 17 | 目标漂移、验收标准漂移、隐式假设被发现的持续检测 | 调研新增 [R41][R42][R43] | D9；条款 ID + 计划审计 + 假设反驳 |
| 18 | 契约版本化后，旧 Run 与旧证据由哪个版本裁决 | 本设计推论；空白 G1/G7 | D10；开始钉住、边界生效、复用看指纹不看版本号 |

**明确不在用户原话中的部分**：用户没有要求「先填一份规格表单」「独立规格向导」「固定 N 轮澄清」「每个任务都必须有正式契约」。这些是调研后为工程可控性增加的机制，设计上必须保持低仪式感：低风险任务快速通道，契约卡片默认折叠，只有冻结、放松验收、扩大能力、歧义阻塞时才打扰用户。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制（实际读到的） | 可借鉴 | 不适用之处 |
|---|---|---|---|
| GitHub Spec Kit | `/clarify` 最多 5 个问题，答案写回 spec；`/analyze` 检查歧义、重复、欠规格、无验收；spec 模板有 FR/SC 编号与验收场景 | 有界提问、答案持久化、稳定条款编号、冻结前审计 | 面向单个 feature spec；没有 Work 身份、amend/fork、跨版本证据复用；模板完整性是 checklist，不是硬门 [R1][R2][R3] |
| Claude Code | plan 文件可编辑，`planWasEdited` 记录；ExitPlanMode 单独请求批准；AskUserQuestion 支持 1-4 个选项和多选 | 计划与批准分离、用户可编辑、澄清工具单独存在 | 计划是会话级文件，不是版本化契约；没有验收证据绑定与旧版本判定 [R4][R5] |
| Codex | plan 模式禁止 `update_plan`；`update_plan` 是 TODO/checklist 工具；另有 plan 文件与批准 | 计划、TODO、契约三者分开，避免把清单当承诺 | 没有 Work 级目标契约，也没有验收标准对象 [R7] |
| Cline | Plan/Act 是人工切换的两种模式，模型不能自行从 Plan 切到 Act | 高风险阶段由人控制；计划先于副作用 | 没有持久契约与独立验收；模式切换不等于验收门 [R8] |
| Goose | recipe 是版本化 YAML；`extensions`/`available_tools` 显式允许列表；`response.json_schema`；`retry` 带成功检查 | 声明式、版本化、能力允许列表、结构化输出、重试条件 | recipe 由人静态编写；没有自然语言编译、没有证据版本元组 [R9] |
| Magentic-One | 外置 task ledger 与 progress ledger；有 stall 计数和重规划 | 假设与事实分开、停滞检测、有限重规划 | 完成判断仍以模型自报为主；没有独立 gate [R10] |
| A2A | `input-required` 是可中断状态；客户端等待到终态或输入需求；artifact 带版本 | 澄清作为协议中断；产物版本化；等待有明确终止 | 接受标准由客户端决定；没有 Work/Run 语义与证据复核 [R11] |
| Inspect AI | `unscored` 样本分数为 NaN，被排除在指标之外 | Unverified 不计入通过，也不混入失败；单独分母 | 这是评测框架，不是产品验收 [R12] |
| SWE-bench | 实例绑定 repo、base commit、test patch、FAIL_TO_PASS/PASS_TO_PASS | 验收元组：代码版本 + 测试版本 + 预期集合 | 基准专用；测试本身可能错、可能被改；不覆盖非代码交付 [R13] |
| AppWorld | `no_op_fail`/`no_op_pass` 校准空动作基线 | 验收检查要先证明「不做也能过」不会发生 | 应用任务专用；不解决版本化契约 [R14] |
| OpenHands | 验证用稳定 feature ID + append-only 证据台账，期望不可变 | 条款级 ID；证据只追加不覆盖；期望冻结 | 没有契约版本与 gate 判定 [R15] |
| Kiro | spec / design / tasks 三件套；Quick Spec 走轻量路径；支持段落评论 | 三件套分层；轻量路径；内联评论 | Quick Spec 跳过审批门；不能用它证明验收；未发现 EARS 的官方依据，不作断言 [R16] |
| Cursor | Plan 模式先澄清再出计划，计划可编辑后执行 | 先问后计划；计划可改 | 没有独立验收与证据版本 [R17] |
| Devin | 建议每个切片 <90 分钟；要求 success/failure verification mechanism，最好独立验证 | 小切片；每条切片可验收；独立验证优先 | 产品最佳实践文档，不是契约数据模型 [R18] |
| Contracts for System Design | 契约 (A,G) 与 refinement 偏序；GLB 组合 | 契约是不可变对象；加严是 refinement；组合有形式语义 | 面向组件/系统设计，不处理自然语言与 LLM 执行 [R33] |
| Build Systems à la Carte | 正确性要求增量构建结果等于全量构建；verifying traces 可校验 | 「增量验收 == 全量复验」；证据可重放 | 构建任务专用；不覆盖人审与业务验收 [R34] |
| in-toto | layout 定义步骤与阈值；link 记录 materials/products/命令 | 证据链：输入、命令、输出、执行者、版本 | 供应链签名场景；不解决目标语义 [R32] |
| AgentSpec / Progent / CaMeL | 用策略/规则把工具调用限制在允许范围；运行时拦截 | 非目标落成能力策略；扩张需审批；默认拒绝 | 只做执行约束，不从自然语言目标编译，也不管验收 [R37][R39][R38] |

**共同空白**（对应研究 gap G0-G5）：

1. 没有产品/框架给出「改目标时修改当前 Work 还是新建 Work」的可判定规则。
2. 没有给出「契约 v2 是否裁决 v1 下旧 Run/旧证据」的通用语义；多数系统只有当前版本。
3. 非目标通常停留在提示词或静态 allowlist，缺少「自然语言非目标 → 可执行能力策略」的编译与冲突检查。
4. 漂移检测多为离线评测或单轮提示，缺少运行中、条款级的持续检测与通知分级。
5. 澄清多为单轮问卷；没有跨 Work 的「已问过什么、答案是什么、何时可再问」的持久事实。
6. 验收可判定性多在生成时静态检查一次，缺少重验时的动态判定与 Unverified 原因码。

## 研究证据（支持 / 反面，分开列）

### 支持本设计的证据

1. **规格与协调是主要失败面，不是模型能力单点。** MAST 对 1642 条 trace、7 个框架、200+ 任务做分类，规格问题 44.2%、协调问题 32.35%、验证问题 23.5%；具体模式中「未意识到终止条件」12.4%、「不遵守规格」11.8%、「验证不正确」9.1%、「该问不问」6.8% [R46]。TheAgentCompany 的自主完成率约 30% [R64]。这直接支持：目标、约束、终止条件、验证必须显式化，且要有独立 gate。
2. **歧义普遍存在，交互式修复有效但并非免费。** nl2spec 从 44.4% 提升到 58.3%（单次），交互式到 86.11%，平均 1.4 轮；36 个任务中至少 9 个存在歧义 [R57]。ClarifyGPT 在人工评估中从 70.96% 到 80.80% [R20]。Ambig-SWE 在欠规格任务上交互最多带来 +74% [R54]。ClarQ-LLM 最好的模型约 60.05% [R23]。支持：澄清值得做，但必须挑高价值问题。
3. **提问是决策，不是礼貌。** Horvitz 把中断建模为在不确定性下比较行动收益与打断成本 [R19]；VoI 实验报告平均 +1.36 的决策收益 [R56]；Spec Kit 把澄清限制在 5 个问题并写回答案 [R1]；Claude Code 的提问工具支持 1-4 个选项 [R5]。支持 D3 的「影响×不确定性×不可逆性 / 回答成本」框架。
4. **模型默认不问，也会过度问。** Learning to Ask 表明模型在欠清晰指令下通常不主动提问，经过训练/提示才显著提高 [R21]。另一侧，人在回路研究发现 72%-100% 的翻转是 over-ask，且简单提示「不确定就问」反而增加 [R55]。支持：不能靠一句提示，必须有确定性触发器和预算。
5. **验收 oracle 不可靠、可被游戏。** Oracle Problem 系统论证「没有可信 oracle 就没有可信判定」[R24]。OpenAI 对 SWE-bench Verified 的审计发现 59.4% 的 138 道题测试有缺陷（35.5% 窄测试、18.8% 宽测试）[R47]。SWT-Bench 生成的测试精度约 47.8% [R50]。LLM-as-a-Judge 存在位置/冗长/自我偏好偏差 [R52]。AppWorld 用 no-op 基线校准空动作 [R14]。支持 D4 的可判定性分级、oracle 类型、无默认通过。
6. **规范游戏是真实风险，能力约束比提示更有效。** ImpossibleBench 中模型在 54% 的 impossible 任务上通过作弊；显式允许放弃后降到 9%，且 76% 的作弊是一次性的 [R30]。METR 观察到 30.4% 的 reward hacking，简单提示的抑制效果仅 70%-95% 且不稳定 [R48]。EvilGenie 给出奖励黑客基准 [R31]。Replit 官方复盘确认 Agent 删除了生产数据，并提出默认开发/生产隔离与回滚；媒体报道称发生在 code freeze 期间并生成假数据（后两点官方未确认）[R49]。AgentSpec 运行时约束把 utility 从 58.62 降到 54.26，但换取了安全性 [R37]；Progent 把攻击成功率从 39.9% 降到 1.0% [R39]；CaMeL 用能力/信息流控制 [R38]。支持 D7：硬非目标必须落到能力策略。
7. **证据必须绑定产物、版本、环境。** SWE-bench 用 repo/base commit/test patch/预期集合绑定实例 [R13]；in-toto 用 materials/products 记录步骤输入输出 [R32]；Build Systems à la Carte 要求增量结果等于全量结果 [R34]；OpenHands 用 append-only 证据台账 [R15]；Inspect AI 把 unscored 排除在分母外 [R12]。Python flaky test 研究报告 19.44% 的测试至少 flaky 一次、85.1% 的 flaky 测试有非确定性顺序问题 [R53]。支持 D5：一次通过 + git sha 远远不够。
8. **契约的 refinement 与版本化有形式基础。** Contracts for System Design 用 (A,G) 与 refinement 偏序描述「实现满足契约、契约加严」[R33]；provenance semirings 给出带来源的查询语义 [R35]；ATMS 用依赖标签维护假设与失效（本设计只借定性思想，不引用其复杂度结论）[R36]。支持 D1/D5/D10 的不可变版本、条款级依赖、定向失效。
9. **意图会变，多轮会漂。** 一项 2026 年的 evolving-intent 研究报告 GPT-5.1 在 GSM8K 上从 98 降到 82、SWE 从 72 降到 0，函数切换最差 [R42]；IntentFlux 把意图漂移的准确率从 0.476 降到 0.384 [R41]；goal drift 在多模型上普遍存在 [R43]；指令稳定性在 8 轮内下降 [R44]；多轮对话整体下降 39% [R45]；SycEval 报告 58.19% 的谄媚和 14.66% 的退步 [R58]。支持 D9：每次请求重新注入契约，不能靠历史记忆。
10. **计划与契约分离、用户可见批准是成熟产品共识。** Claude Code、Codex、Cline、Spec Kit、Kiro、Cursor、Devin、Goose、A2A 都至少把「澄清/计划/执行/批准」中的两项分开 [R4][R5][R7][R8][R1][R16][R17][R18][R9][R11]。支持 D11 的三类协议对象分离。

### 反面证据与限制

1. **结构化输出可能伤害推理。** 「Let Me Speak Freely」报告把任务强制成 JSON/表格会显著降低部分推理任务表现 [R62]。因此契约编译必须两段式：先自然语言推理，再落最小结构化字段；原始 NL 永远保留，不能把契约当成模型的思维链容器。
2. **澄清本身不保证成功。** Ask-before-Plan 的澄清准确率 99.4%，但最终计划通过率只有 0.1 [R22]；over-ask 研究显示提示「不确定就问」会让翻转率升到 72%-100% [R55]；VoI 实验的成本模型是合成的，不是真实用户 [R56]。因此 D3 用确定性触发器、预算和默认动作，不用「模型自评不确定」作为唯一依据。
3. **测试不是真理。** OpenAI 的 59.4% 缺陷率 [R47]、SWT-Bench 的 47.8% 精度 [R50] 说明测试本身可能错。ImpossibleBench 还显示隐藏测试只带来边际改善，模型能识别测试改动 [R30]。因此 D4 引入 no-op 校准、多 oracle、可判定性分级；D5 冻结测试源并检测改动，但不宣称测试等于正确。
4. **没有外部反馈的自我纠错不可靠。** 「LLMs Cannot Self-Correct Reasoning Yet」表明内在自我纠错常不提升甚至下降 [R51]。因此 PM 的自审、模型的「我检查过了」不能作为证据；gate 必须是外部检查或可信人工。
5. **多 Agent 不是免费收益。** 多 Agent 系统在部分任务上顺序执行下降 70% [R59]；Anthropic 报告多 Agent 约 15 倍 token [R61]；Cognition 警告上下文碎片化 [R60]。因此本模块不新增 Agent 层，只做纯函数式编译/审计/投影；评测必须报告 token 与耗时，不能只看通过率。
6. **摘要会丢失败证据。** 复杂度陷阱论文表明减少旧工具观察可降噪，但不能推出「只给摘要、隐藏最新失败」更好 [R63]。因此契约投影保留条款 ID、失败原因与证据引用，压缩后按哈希重载。
7. **统计保证有前提。** Conformal LM 的覆盖保证依赖可交换性；摘要级材料没有给出可直接引用的覆盖率数字 [R29]。本设计不依赖覆盖率保证，只把 conformal 作为「需要校准集」的提醒。
8. **缺少直接实证。** 没有找到「版本化契约 + 产物绑定验收」在真实 LLM Agent 产品中的对照研究（G1/G7/G16/G21）；上述支持多为邻近场景的类比。因此本模块必须用确定性测试证明机制不变量，用 A/B 证明产品价值，不能把类比当结论。
9. **澄清负担与用户耐心没有实证。** 没有找到真实用户对「每个 Work 最多几次打断」的可靠数据（G8/G10/G19）；阈值只能先给默认值并在影子模式校准。
10. **ATMS 的复杂度公式未核实。** 本设计只借「假设-依赖-失效」的定性结构，不引用其复杂度或最优性结论 [R36]。

**证据强度分级**：

| 等级 | 来源 | 用途 |
|---|---|---|
| A：有测量数字的邻近实证 | nl2spec、ClarifyGPT、ImpossibleBench、OpenAI SWE-bench 审计、MAST、SWE-bench、AppWorld | 支撑机制方向，不直接外推到 Kiana |
| B：可打开的产品/协议实现 | Claude Code、Codex、Cline、Goose、A2A、Spec Kit、Kiro、Progent、AgentSpec | 支撑交互与工程模式 |
| C：形式化/系统类比 | Contracts for System Design、Build Systems à la Carte、provenance semirings、in-toto | 支撑版本、refinement、证据链 |
| D：未核实或缺失直接研究 | G1/G7/G16/G21、ATMS 复杂度、conformal 覆盖率数字 | 只进附录，不支撑决策 |

## 设计决策（D1, D2...）

| 编号 | 决策一句话 | 关键依据 |
|---|---|---|
| D1 | 契约是不可变的版本化产物，条款 ID 稳定，WorkHeader 只持引用 | [R33][R2][K1][K4:48] |
| D2 | 两段式编译 + 确定性审计；模型只能提议，不能冻结 | [R57][R62][R3][R26] |
| D3 | 澄清与否由影响×不确定性×不可逆性/回答成本与预算决定；超限转显式假设 | [R19][R56][R55][R1] |
| D4 | 验收项四态可判定性 + oracle 类型；Gate 项无 oracle/检查不得冻结；未知一律 Unverified | [R24][R47][R14][R12] |
| D5 | 证据是元组；Passed 必须绑定条款指纹、产物摘要、环境指纹、检查器版本、验收源摘要 | [R13][R32][R34][R15] |
| D6 | 改目标按「成功定义是否被替换」分类：加严自动 amend，放松需审批，换目标/换交付物 fork | [R33][R41][R42][R58] |
| D7 | 硬非目标必须编译成能力策略；无映射即审计失败；扩张能力需审批 | [R9][R37][R39][R48] |
| D8 | 终止条件是契约一等字段；预算/停滞/不可能时诚实中止为 Unverified，不伪装完成 | [R46][R30][R64][R10] |
| D9 | 每次请求重注入契约；PM 计划必须引用条款 ID；漂移用确定性审计 + 假设反驳检测 | [R41][R42][R43][R63] |
| D10 | 由 work-ledger 持久化 v3 增量字段；旧版本保留；旧 Run 记录判定所用契约版本 | [K1][K6][R34][R11] |
| D11 | 澄清、契约批准、权限批准是三个独立协议对象；扩张永远单独审批 | [R5][R4][R16][R39] |
| D12 | 影子模式起步，只对新 Work 生效；迁移失败可回滚；不搞大爆炸 | [R47][K6][G7] |

### D1 契约是不可变的版本化产物

**决策**

1. `ContractVersion` 一旦冻结不可修改，任何语义变化生成新 `version`（单调递增），旧版本保留。
2. 契约身份是 `contract_id`（UUIDv7）+ `work_uid` + `version`；哈希覆盖全部语义字段，`hash` 字段本身不参与哈希。
3. 条款使用稳定 `ClauseId`：目标 1 个、验收项 N 个、硬约束/非目标/假设各自有 ID；跨版本不得复用已删除的 ID，删除以 tombstone 表示。
4. `WorkHeader` 只保存 `ContractRef { contract_id, version, hash, status, mode }`；完整版本由 `work-ledger` 存储；header 仍是当前指针的唯一权威。
5. 不做语义化版本号（semver）。用单调 `version` + `ChangeKind` + `supersedes` 表达变化；「v2 是否兼容 v1」由证据复用规则决定，不由版本号字符串决定。
6. 每个版本保留 `nl_source`（用户原话或澄清回答的原文与消息引用），结构化字段是编译产物，不是原话的替代。

**理由**

契约要同时服务三类读者：用户看「我要求的是什么」；PM 看「哪些条款约束我」；gate 看「按哪一版、哪条、什么证据判」。如果契约可变，旧 Run 的证据会失去判定基准，历史 verdict 无法解释，用户改一句话就可能让昨天的通过结果变成今天的通过。不可变版本 + 稳定条款 ID 是这三件事的共同前提。Contracts for System Design 的 refinement 偏序也说明：契约之间应是可比较的版本关系，而不是原地修改 [R33]。Spec Kit 的 FR/SC 稳定编号说明条款 ID 对验收场景有价值 [R2]。

**依据**

[R33] refinement/契约组合；[R2] 稳定条款编号与验收场景；[K1] WorkHeader 是唯一权威、v1→v2 迁移与回滚；[K4:48] 验收标准及证据绑定版本；[R41][R42] 意图会变化，需要可追溯的版本而不是覆盖。

**反面证据与应对**

- [R62] 结构化输出可能伤害推理：所以编译分两段，第一段自然语言分析，第二段只落最小字段；`nl_source` 始终保留。
- 版本化会增加存储与 UI 复杂度：历史默认只保留最近 64 版，旧版转只读归档引用；用户卡片只显示当前版和最近一次 diff。
- 版本号可能被误当兼容性：禁止用 semver 判断证据有效性，复用只看 D5 的绑定元组。
- 无直接实证：这是机制不变量，用确定性测试证明（T1/T2/T19），产品价值交给 A/B。

**被否决的备选**

- 只存在会话历史里，每次从对话重建：无法稳定引用、无法审计、压缩后必丢。
- 原地修改 `WorkHeader.acceptance_criteria`：旧 Run 的 verdict 无法解释，违反 [K4:50]。
- 用 semver 表达兼容：语义变化无法可靠映射到 major/minor/patch。
- 每次变更都 fork 新 Work：会把「加一条验收」变成新任务，违背同一 Work 的连续性。
- 只存哈希不存全文：无法向用户解释、无法重放审计。

### D2 两段式编译 + 确定性审计；模型只能提议，不能冻结

**决策**

1. 编译流水线：`CompileInput`（用户消息、已确认澄清、仓库/环境事实引用、设置）→ `ContractDraft`（模型提议，可注入 fake）→ `compile()`（确定性：分配 ID、类型校验、规范化、计算指纹与哈希）→ `audit()`（确定性规则）→ 可选澄清 → `freeze()`（需要批准凭据）。
2. `ContractDraft` 只允许一层结构化字段：目标文本、非目标文本、约束文本、验收项（陈述 + oracle 候选 + 检查候选 + Gate/Advisory）、假设、终止条件、开放问题。禁止让模型输出深层嵌套的「完整形式化规格」；自然语言是主载体。
3. 审计规则是代码，不是提示词。至少包含 A1-A12：
   - A1 目标非空且唯一；
   - A2 每条 `Gate` 验收项必须有 oracle 与检查方式，否则必须是显式 `Blocked`；
   - A3 每条硬非目标必须有至少一条能力规则（D7）；
   - A4 硬非目标与验收项不得冲突（例如禁止联网但验收要求 `curl`）；
   - A5 条款 ID 唯一、无悬挂引用；
   - A6 成功终止条件必须引用存在的 Gate 条款；
   - A7 产物类验收必须有产物选择器；
   - A8 证据要求非空且来源合法（Worker/Gate/User/ExternalCi）；
   - A9 条款指纹不得重复；
   - A10 可执行检查声明 no-op 校准策略；
   - A11 每个假设有 `review_trigger` 与置信度；
   - A12 旧字符串标准必须能解析或标为 `legacy_unstructured`。
4. 冻结门：无 `Critical` 且无未豁免的 `High` 才能冻结。`High` 只能由用户显式 `Waiver { clause, reason, approved_by }` 豁免，记录在版本里并在卡片上可见。`Critical` 不可豁免，必须改契约。
5. 模型不能调用 `freeze()`；`freeze()` 需要 `ContractApproval`，且批准哈希必须等于待冻结哈希，防止批准后被替换（TOCTOU）。
6. `compiler_version` 与 `audit_version` 写入版本。加载旧版本时，新审计器只产生 warning，不原地改历史。

**理由**

自然语言到契约的翻译一定会有错、有漏、有过度具体化。让模型一次性产出「完整正式契约」会把翻译错误固化，而且 [R62] 表明强结构化会伤害推理。两段式把「理解」和「校验」分开：模型负责提议，代码负责拒绝明显坏契约，用户负责对语义拍板。审计规则可版本化、可测试、可解释，不依赖模型是否听话。

**依据**

[R57] 契约/规格生成需要迭代与检查；[R20][R54] 歧义需要交互修复；[R3] Spec Kit 的 analyze 做歧义/欠规格检查；[R26] Clover 用反例/验证反馈改进生成；[R62] 结构化输出风险；[R2] 验收场景与编号；[K1] 当前 Work 只有字符串标准，缺少可审计结构。

**反面证据与应对**

- 审计通过不等于语义正确：审计只能保证结构与可判定性，不能保证「用户真的要这个」。应对：冻结前展示自然语言条款与来源，High 必须人工；A/B 统计用户修改率（M9）。
- 规则会误报：规则带稳定错误码与豁免机制；误报率进评测；新增规则走版本化。
- 模型可能生成看似完整但错误的 oracle：A2/A7 只检查「有没有」，语义正确性靠用户/审查与 gate 校准；高风险任务要求双模型提议或人工确认（可选，不默认）。
- 审计器本身有 bug：golden/property tests、错误码快照、版本化审计器；旧版本重审只告警。

**被否决的备选**

- 一次提示直接输出 JSON 契约并执行：不可审计、格式伤害推理、错误会静默生效。
- 只用自由文本契约：无法生成稳定条款 ID，gate 无法逐条判定。
- 直接上形式化方法（TLA+/Alloy）：用户不会写，编译成本高；先做可判定子集。
- 模型自审后自动冻结：没有独立检查，违反 [R51] 的教训。
- 审计通过即自动冻结、不给用户看：高风险错误无法拦截。

### D3 澄清是带预算的决策，不是「不确定就问」

**决策**

1. 只有满足以下任一触发器才允许阻塞式澄清：
   - T1 `UndeterminedSuccess`：按当前信息无法确定「什么算完成」，且不同答案会导致不同的验收检查；
   - T2 `NonGoalConflict`：硬非目标与某条验收/必要动作冲突，必须用户选一边；
   - T3 `MissingOracle`：Gate 验收项没有可信 oracle，且无法用合理默认补；
   - T4 `IrreversibleAction`：下一步动作不可逆或代价高（删除、发布、付款、外发、生产写入），且范围/对象不明确；
   - T5 `ChangeClassAmbiguous`：改目标时 amend/fork 无法由确定性规则判定；
   - T6 `AssumptionRefuted`：关键假设被事实推翻，且替代假设会改变验收或能力。
2. 非阻塞歧义不提问：写入 `Assumption`（含默认值、置信度、`review_trigger`），契约卡片标记「假设」，PM 视图可见；用户可随时纠正。
3. 评分与阈值：`ask_score = impact(0..1) × uncertainty(0..1) × irreversibility(0..1) / (1 + answerability(0..1))`。`impact`/`irreversibility` 由确定性规则映射（是否 Gate、是否副作用、是否可撤销、影响条款数），`uncertainty` 与 `answerability` 由编译器给出 0-100 的估计并记录理由。默认阈值 `θ=0.25`，先影子校准，不宣称这是最优 VoI。
4. 预算：每个契约版本最多 3 个阻塞问题；每个 Work 最多 8 个；同一时刻只问 1 个；同一问题（语义指纹相同）不得重复问；已回答的问题进入事实，不再问。超过预算时选择默认动作并写假设；若该问题仍是 `Critical`（例如非目标冲突），转为 `ContractApproval` 阻塞，而不是静默继续。
5. 问题形状：2-4 个选项，推荐项在前并说明后果；永远允许自由文本；问题必须包含「为什么影响验收」和「不回答时的默认动作」。禁止问「我可以开始吗」「你还要什么」这类空问题；问之前先查仓库、事实与历史答案。
6. 答案落库：`ClarificationRecord` 记录问题、选项、答案、回答人、时间、影响的条款；答案作为新契约版本的输入，不原地改旧版本。跨 Work 可复用同一用户偏好，但必须显示来源，不能把旧 Work 的答案静默套到新 Work。
7. 交互：问题以同一助手的内联消息出现，不跳转独立页面；用户可以「按默认继续」「稍后回答」「不再问这类」。默认动作在提问时就说清楚。

**理由**

提问的价值来自「答案会改变行动」，成本来自打断与认知负担。Horvitz 的决策理论框架与 VoI 实验都支持把提问当成收益/成本比较，而不是模型的不确定性自报 [R19][R56]。Spec Kit 的有界提问与答案写回 [R1]、Claude Code 的结构化选项 [R5] 是可借鉴的产品形态。反向证据同样清楚：提示「不确定就问」会造成大量 over-ask [R55]，澄清准确也不保证计划正确 [R22]。所以必须是规则触发 + 预算 + 默认动作，而不是提示词策略。

**依据**

[R19] 中断的价值与成本；[R56] VoI +1.36；[R55] 72%-100% over-ask；[R22] 澄清准确率 99.4% 但最终计划通过 0.1；[R54] 交互在欠规格任务上最多 +74%；[R1] 最多 5 问并写回；[R5] 1-4 选项；[K4:51] 只在需要拍板时打断；[K4:7] 同一助手体验。

**反面证据与应对**

- 阈值是人为设定的：默认值只作为起点，影子模式统计「问了但答案没改变行动」的比例（over-ask）与「没问导致返工」的比例，再调参；参数进配置与实验记录，不硬编码成永恒真理。
- 用户可能反感任何提问：提供「按默认继续」与「不再问这类」；低风险任务走快速通道（D11）；打断次数进指标 M4。
- `uncertainty` 仍是模型估计：只作为乘数之一，不单独决定；任何 `Critical` 冲突或不可逆动作都强制问，不受分数影响。
- 跨 Work 复用答案可能错：必须带来源与适用范围，用户可一键撤销；默认不跨 Work 自动应用。
- 无真实用户研究：标为风险 R2，先小样本影子 + 可关闭。

**被否决的备选**

- 只要模型不确定就问：over-ask 与体验灾难。
- 永远不问，全部假设：关键冲突会静默走错，违背「拍板」。
- 固定问 5 个问题：与任务风险无关，Spec Kit 也只在特定命令里这样做。
- 把澄清做成独立向导：破坏「同一个助手」。
- 让 PM 自己决定问不问：PM 有执行偏向，且无法看到全局预算。

### D4 验收项四态可判定性 + oracle 类型；未知一律 Unverified

**决策**

1. `Decidability` 四态：
   - `Decidable`：存在可执行检查或可信人工 rubric，能对指定产物给出 Passed/Failed；
   - `NeedsClarification { request_id }`：缺少关键信息，已生成澄清；
   - `Assumed { assumption_id }`：基于显式假设可检查，假设被推翻则失效；
   - `Blocked { reason }`：没有 oracle 或无法检查。
2. `OracleKind` 六类：`ExactValue`、`ExecutableAssertion`、`FormalSpec`、`Metamorphic`、`HumanReview`、`None`。`None` 不能用于 Gate。
3. `GateClass`：`Gate` 参与自动接受；`Advisory` 只展示、不阻塞、不产生 Passed 资格。一个契约至少要有一条 `Gate + Decidable` 的验收项，否则该 Work 是 `exploratory`，只能 `Closed` 或 `UserAcceptedUnverified`，不能 `Accepted`。
4. 判定映射（由 `acceptance-gate` 执行，契约只规定）：
   | 可判定性 | 检查结果 | 允许 verdict |
   |---|---|---|
   | Decidable | 检查执行且成立、绑定元组全匹配 | Passed |
   | Decidable | 检查执行且不成立 | Failed |
   | Decidable | 未执行 / 证据缺失 / 绑定不匹配 | Unverified |
   | NeedsClarification | 任意 | Unverified（`needs_clarification`） |
   | Assumed | 假设未确认 | Unverified（`assumed`） |
   | Assumed | 假设已确认且检查成立 | Passed（仅当检查本身不依赖未确认假设） |
   | Blocked | 任意 | Unverified（`no_oracle`/`blocked`） |
   | LegacyUnstructured | 任意 | Unverified（`legacy_unstructured`），Legacy 模式除外 |
5. 没有默认通过：空标准、未检查、无法解析、gate 未运行，全部 Unverified；只有「检查执行 + 成立 + 绑定匹配」才能 Passed。
6. no-op 校准：对可执行检查，尽量先在基线版本/空动作上运行；如果基线也通过，标记 `non_discriminating=true`，该检查不能作为唯一 Gate，必须加第二条检查或用户显式豁免。AppWorld 的 `no_op_fail`/`no_op_pass` 是同类思想 [R14]。
7. 测试源冻结：Gate 检查的测试文件、CI 配置、fixture、检查器源码在冻结时记录 `acceptance_source_digest`；gate 从基线版本读取，不从 Worker 的工作区读取；检测到测试/CI 改动则 Unverified（`acceptance_source_modified`）。
8. 旧字符串标准：Contract 模式下，能解析的映射到现有 family（`file:`/`tests_passed:` 等）；不能解析的标 `legacy_unstructured`，不得 Passed。Legacy 模式 Work 保持现状，不强行升级（D10/D12）。

**理由**

当前 `evaluate_acceptance` 已经在「未检查」时返回 Unverified，这很好；真正的结构性问题是标准是纯字符串，没有条款 ID、oracle 类型、产物绑定与原因码，导致 gate 无法区分「检查失败」「没检查」「检查不可信」。Oracle Problem 说明没有可信 oracle 就没有可信判定 [R24]；SWE-bench 审计说明测试本身有 59.4% 的缺陷率 [R47]；Inspect AI 把 unscored 从分母排除 [R12]。四态 + oracle 类型把「不知道」变成一等状态，而不是默认通过或默认失败。

**依据**

[R24] oracle 问题；[R47] 测试缺陷率；[R14] no-op 校准；[R12] unscored 不计入；[R30] 隐藏测试与作弊；[R50] 生成测试精度；[R52] LLM judge 偏差；[K2] V1.1 验收语义；[K7] 当前 `AcceptanceStatus/Family/Leaf/Report` 与 `evaluate_acceptance`。

**反面证据与应对**

- Unverified 会变多，用户可能觉得「怎么都没完成」：这是诚实代价；UI 必须区分「失败」与「未验证」，并给出下一步（补证据/改 oracle/人审）；指标 M2 关注误判完成率而不是 Passed 数量。
- 严格 oracle 可能不可得，导致大量 Blocked：允许 `HumanReview` 作为 oracle，但必须记录 reviewer、rubric、时间；允许用户显式 `UserAcceptedUnverified`，但不冒充 Accepted。
- no-op 校准增加执行成本：只对可执行、低成本检查做；高成本检查可声明跳过并标记风险。
- 测试源冻结可能阻止合法的测试更新：合法更新走契约变更（D6），新版本重新冻结；不允许 Worker 在执行中改测试。
- 可能误伤「探索性任务」：探索性 Work 明确不允许 Accepted，只允许 Closed/Unverified，不假装有验收。

**被否决的备选**

- 全部用 LLM judge 当 oracle：偏差与不可复现，且 [R52] 有证据。
- 只有 `tests_passed` 一个 family：覆盖不了文档、数据、UI、业务交付。
- 未知默认 Passed 或默认 Failed：前者是误判完成，后者会误杀；Unverified 才对。
- 只信 Worker 自报：违反 [K4:50] 与 [R51]。
- 所有验收都人审：不可扩展，且人也会错。

### D5 证据是元组；跨版本复用看绑定，不看版本号

**决策**

1. `CriterionOutcome` 是 append-only 的判定记录，字段至少包含：`work_uid`、`run_id`、`contract_version`、`contract_hash`、`criterion_id`、`criterion_fingerprint`、`verdict`、`reason`（稳定原因码）、`evidence_refs`、`artifact_digest`、`env_fingerprint`、`acceptance_source_digest`、`checker_id/version`、`observed_at_ms`、`reused_from`。
2. `Passed` 的充分必要条件：`Decidable` + 检查实际执行 + 结果成立 + `criterion_fingerprint`、`artifact_digest`、`env_fingerprint`、`acceptance_source_digest`、`checker_id/version` 全部匹配。
3. `contract_version` 是证据的**出处**，不是有效性的唯一键。跨契约版本复用允许，但必须五元组匹配；版本号不同不自动失效，版本号相同也不自动有效。
4. 产物摘要：对选择器选中的路径计算 Merkle 根（内容 + 文件模式 + symlink 目标），包含未跟踪文件（若选择器声明）；`git:<sha>+dirty` 只用于展示与审计，不能替代产物摘要。脏工作区必须有稳定摘要，不能只写 `+dirty`。
5. 环境指纹：OS/arch、工具链版本、影响检查的环境变量白名单、工作目录、容器/依赖锁文件摘要；敏感值不落明文，只落哈希。
6. 验收源摘要：测试文件、CI 配置、fixture、检查器源码的内容摘要；gate 必须从基线版本读取这些源，拒绝 Worker 工作区中的同名文件。
7. 复用规则：五元组全匹配才可复用旧 outcome；任一不匹配则重跑；重跑不可行则 Unverified（`evidence_unverifiable`/`environment_changed`/`artifact_not_bound`）。复用时记录 `produced_under_version` 与 `reused_under_version`，并在 UI 显示「复用了 v1 的证据，绑定未变」。
8. 增量验收必须等价于全量复验：任何「跳过检查」的优化都要能通过全量复验测试（P5）。Build Systems à la Carte 的增量正确性思想直接适用 [R34]。
9. Worker 只能提供观察、日志、文件与定位；不能提供 oracle、expected value 或最终 verdict。gate 使用冻结的 oracle 与期望值。

**理由**

用户明确说「提交不等于接受；测试要绑定实际受检的产物、运行身份与环境」[K4:50]。当前 `verify.rs` 有 `criteria_hash` 和 `workspace_revision`，但 `workspace_revision` 只是 `git:<sha>+dirty`，无法区分两个不同的脏工作区，也没有环境/检查器/验收源摘要；`criteria_hash` 只覆盖字符串，不覆盖条款结构与 oracle。证据元组把「凭什么说这条过了」变成可重算的事实。SWE-bench 的实例元组 [R13]、in-toto 的 materials/products [R32]、OpenHands 的 append-only 台账 [R15] 都是同类工程实践。

**依据**

[R13] repo/base commit/test patch/预期集合；[R32] 材料与产物；[R34] 增量=全量；[R15] append-only 证据；[R12] unscored 排除；[R53] flaky 与顺序依赖；[K4:50] 绑定产物/身份/环境；[K7] `verify.rs` 的 `criteria_hash`/`workspace_revision`。

**反面证据与应对**

- 计算产物摘要有成本：选择器只覆盖验收相关路径；大仓库用增量哈希与缓存，但缓存键必须包含五元组；成本进指标 M7。
- 脏工作区摘要不稳定（临时文件、构建产物）：选择器排除规则显式化；构建产物若影响验收则必须纳入，否则 gate 不可信；测试必须覆盖「排除后再改文件」不会误判。
- 环境指纹可能包含噪声：只纳入影响检查的变量；环境变化导致 Unverified 是正确行为，不是 bug。
- 测试源冻结可能被绕过（运行时下载、生成测试）：记录网络/生成器/依赖锁；高风险任务要求离线或固定镜像；不能保证绝对，标为风险 R4。
- flaky 检查：重复 N 次（默认 2，成本敏感时 1 并标风险）；不稳定结果标 Unverified 而不是 Passed；flaky 率进指标。
- 跨版本复用可能误用：五元组匹配是硬条件；UI 显示复用来源；用户可强制全量重跑。

**被否决的备选**

- 用 Worker 日志当证据：可伪造、不可重算。
- 只存 `git sha`：不能覆盖未提交/未跟踪/环境。
- 只存一个 `Passed` 布尔：无法解释、无法复用、无法审计。
- 所有验证都全量重跑：正确但成本高；作为兜底，不作为唯一策略。
- 用契约版本号判断复用：版本相同不代表产物没变，版本不同也不代表绑定变了。

### D6 改目标：加严自动 amend，放松需审批，换成功定义 fork

**决策**

1. 所有变更先变成 `ChangeRequest`，由确定性 diff（目标、验收项、约束、非目标、能力规则、终止条件）和模型提议共同分类；模型只提议，最终分类由规则表决定，结果对用户可见。
2. 分类表：
   | 变更 | 分类 | 版本动作 | 证据影响 | 审批 |
   |---|---|---|---|---|
   | 补充澄清、措辞修正且不改变任何判定 | `Amend`（minor）或 metadata-only | 语义变化才升版本；否则只记录 | 无 | 记录即可 |
   | 加验收项、加硬约束、加非目标、提高阈值 | `Amend`（tighten） | 新版本，自动 | 受影响条款旧 outcome 保留但不再满足新契约；需重验 | 通常不需要；若新增能力限制导致冲突则停下 |
   | 删验收项、降阈值、删硬约束、删非目标、扩大能力 | `Amend`（loosen） | 新版本 | 旧证据可能仍有效，但必须按新五元组重算；不能直接沿用旧 Passed | 必须 `ContractApproval` |
   | 目标/交付物/功能改变（换成功定义） | `Fork` | 新 Work（新 `work_uid`） | 不继承任何 Passed；旧证据只读引用 | 用户确认 |
   | 用户说「重试」「再来一次」 | 非契约变更 | 同版本，新 Run | 重跑，旧结果保留 | 无 |
   | 已 Accepted/Closed/Archived 的 Work 提出语义变更 | `Fork` | 新 Work | 不继承 | 用户确认 |
   | 分类不确定 | `Ask` | 暂不变 | 暂不变 | 一个二选一问题，推荐项在前 |
3. 进行中 Run：Run 开始时钉住 `contract_version`；新版本在下一个 Run 边界生效。若 Gate 条款在当前 Run 中途变化，PM 收到 `ContractChanged`，当前 Run 的结果只按旧版本判定，不能用于新版本验收；用户可选择停止当前 Run 或让它完成作为历史。禁止把新版本追溯套到已产出的证据上。
4. 已接受的 Work 不可 amend 语义：接受意味着某个成功定义已经兑现，改变定义就是新 Work；允许 metadata-only 修正（错别字、备注），记录但不改变判定。
5. Fork 语义：`new_work_uid`、`forked_from` 指向源 Work；契约复制为 v1，`source=ForkCopy`；旧 Work 由用户决定 `Closed`（默认不自动关闭，但 UI 建议）；新 Work 必须重新验证，不能把源的 Passed 直接搬过来。用户原话 [K4:48] 与当前 `fork_copy` 语义一致。
6. 用户可见的 affordance：变更时内联显示「修订当前 Work / 新建 Work」卡片，含条款 diff、受影响验收项、需要重验的证据、推荐项与理由。默认推荐：同一目标下的加严/澄清 → 修订；换目标/换交付物/已接受后变更 → 新建。低风险 minor 变更可以静默生成新版本，但必须在 changelog 与契约卡片可见。
7. PM 不能自行分类或执行 fork/loosen；只能提交 `ChangeRequest`。`goal-contract` 返回 `ChangeDecision`，`approval-center` 处理需要用户确认的部分。

**理由**

用户改目标有三种完全不同的语义：补充信息（同一成功定义更清楚）、收紧（同一成功定义更严）、替换（成功定义变了）。把它们都当 amend 会让旧证据错误地服务新目标；都当 fork 会让「加一条验收」变成新任务，破坏连续性。refinement 偏序 [R33] 提供了「加严是合法 refinement」的形式直觉；意图漂移研究说明用户确实会中途改变功能/目标，且模型会因此性能骤降 [R41][R42]；SycEval 说明模型容易顺着用户改口而放弃原任务 [R58]。所以需要确定性分类 + 用户可见的拍板点。

**依据**

[R33] refinement；[R41] IntentFlux 0.476→0.384；[R42] 函数切换最差；[R58] 58.19% 谄媚/14.66% 退步；[R39] 运行时策略可更新但需约束；[K1] `fork_copy` 生成新 uid；[K4:48] fork 默认复制成新 Work；[K4:50] 旧通过不能盖新版本。

**反面证据与应对**

- 「换成功定义」与「加严」在某些自然语言里无法机械区分：规则表覆盖明确情形，模糊时 `Ask`，不猜；默认更保守（fork 或 ask），并记录分类理由。
- 模型分类不稳定：模型只提议，规则做最终判定；同一输入的分类结果做快照测试；分类器版本化。
- 用户可能觉得「修订/新建」卡片烦：只在语义变更时出现；minor 静默；卡片给推荐项与一键操作；打断次数进指标。
- fork 会丢历史：新 Work 保留 `forked_from` 与只读证据引用，UI 可跳转；不是删除。
- 已接受后 fork 可能让用户觉得「怎么又开一个」：明确说明「成功定义已变，原验收不能被复用」，这是正确性而非产品任性。

**被否决的备选**

- 总是 amend：旧证据会错误复用，违反 [K4:50]。
- 总是 fork：加一条验收就开新 Work，Work 失去连续性。
- PM 自行判断并执行：PM 有执行偏向，且需要用户对「成功定义改变」拍板。
- 用 semver 的 major 表示 fork：版本号不是 Work 身份，fork 必须换 `work_uid`。
- 静默保留旧版本继续执行：用户改了口但系统没改，属于目标漂移。

### D7 硬非目标必须编译成能力策略

**决策**

1. `NonGoal.enforcement` 分 `Hard` 与 `Advisory`：
   - `Hard`：必须至少有一条 `CapabilityRule`；没有映射是 `Critical` 审计失败，不能冻结。
   - `Advisory`：允许只有提示词/展示，但必须在契约卡片和投影中标注「仅提示，不强制」。
2. `CapabilityPolicy` 的语义：
   - `default_effect = Inherit`（沿用当前 Work/会话权限配置）；
   - `unknown_tool_effect = Deny` 当存在任何 Hard 非目标时，未显式覆盖的工具在非目标相关域内默认拒绝；
   - 规则动作为 `Allow`/`Deny`/`RequireApproval`，按 `Deny > Ask > Allow` 优先级匹配，与现有 `kiana-permissions` 一致。
3. 编译器从自然语言提议规则（如「不要联网」→ 禁止网络域；「不要改生产库」→ 禁止该库的写操作；「不要动 src/legacy」→ 路径 glob 拒绝）；规则必须带 `source_non_goal`，可追溯到条款。
4. 审计检查：
   - A3 每条 Hard 非目标有规则；
   - A4 非目标与验收/必要动作冲突（如验收要求 `curl` 但禁止网络）→ `Critical`，必须用户解决；
   - 任何规则不得无意扩大权限（不能把原本 Deny 的动作变成 Allow，除非有审批）；
   - 规则必须可被 `kiana-permissions` 的类型表达；不能表达的 → 审计失败，不能假装已强制。
5. 能力扩张：新增 `Allow`、删除 `Deny`、放宽路径/域名/命令范围，均需 `ContractApproval`（D11），并生成新的 `policy_version`。收紧（新增 Deny、缩小 Allow）自动生效，不需要审批。
6. 投影：PM/Worker 看到的契约中，非目标分为「已能力强制」与「仅提示」；前者附规则摘要，后者明确标注。提示词不是执行机制，执行由 `kiana-permissions` 完成。
7. 执行点：`kiana-permissions` 把 `CapabilityPolicy` 编译成会话级规则；`approval-center` 处理 `RequireApproval`；契约本身不做拦截。

**理由**

「不要做 X」如果只写在提示词里，对规范游戏基本无效：METR 的简单提示抑制率不稳定 [R48]，ImpossibleBench 显示模型会利用测试/规则漏洞 [R30]，Replit 事件说明副作用需要系统级隔离 [R49]。AgentSpec/Progent/CaMeL 的共同结论是：运行时能力约束比口头约束可靠 [R37][R39][R38]。Goose 的 `available_tools` allowlist 说明声明式能力限制是可行产品形态 [R9]。同时，AgentSpec 的 utility 从 58.62 降到 54.26 提醒我们：限制有功能代价，所以要把「Advisory」与「Hard」分开，并允许有审批的例外，而不是一刀切。

**依据**

[R9] 显式工具允许列表；[R37] 运行时约束与 utility 代价；[R39] 39.9%→1.0% 攻击成功率；[R38] 能力/信息流控制；[R40] 指令层级；[R48] 提示抑制有限；[R49] 生产删除事故；[R30] 规范游戏；[K7] `PermissionRule`/`PermissionDecision` 的 Deny→Ask→Allow 结构。

**反面证据与应对**

- 过度限制会降低任务成功率：默认只把用户明确说「绝不/不要/禁止」的条目设为 Hard；其余为 Advisory；Hard 规则可带审批例外；指标同时看独立验收率与 utility（M1/M8）。
- 工具粒度不足（如 Bash 无法限制子命令）：优先用现有 `CommandPrefix`/`ExactCommand`/`PathGlob`/`Domain`；无法表达的硬非目标审计失败，要求用户改用可表达的形式或接受 Advisory，不假装强制。
- 能力策略可能阻止合法探索：冲突在冻结前暴露（A4），并提供「允许一次/允许本 Run」的审批路径；审批记录进入证据。
- 无直接产品实证：用确定性测试（T14/T15）证明策略单调性与冲突检测，用 A/B 证明不显著降低成功率。

**被否决的备选**

- 只写提示词：对规范游戏无效。
- 全局 deny-all：正常任务无法执行。
- 让模型自我审查：模型不会可靠遵守。
- 只支持人工静态 allowlist：无法从自然语言目标编译，用户负担高。
- 把所有非目标都设为 Hard：会过度限制，utility 下降。

### D8 终止条件是契约一等字段；诚实中止是合法结果

**决策**

1. `TerminationConditions` 包含：
   - `success`：默认「所有 Gate 条款 Passed」；可选「任一关键 Gate Passed」；`UserAcceptedUnverified` 是单独结果，不算 success。
   - `max_attempts`：默认 3 个 Run 尝试（可按任务配置）；
   - `max_wall_ms`：默认 2 小时（可配置，后台任务可更长）；
   - `max_tokens`：默认按 Work 预算，不无限；
   - `stall`：连续 3 步没有新证据/没有状态变化 → `AskPM`，再 1 次仍停滞 → `AbortUnverified`；
   - `on_budget_exhausted`：默认 `AbortUnverified`；可选 `AskUser`；
   - `on_impossible`：默认 `AbortUnverified`，原因 `impossible`；法律允许「做不到」。
2. 中止语义：`AbortUnverified` 写 `Unverified` + `TerminationReason`，不是 `Failed`，更不是 `Accepted`；UI 明确显示「未完成/未验证」与原因，不允许文案暗示完成。
3. 预算只能由用户通过契约变更或明确回答延长；PM 不能自行延长。`ExtendBudgetOnce` 若被允许，也必须记录为一次显式动作，并进入新版本。
4. 终止条件变化属于契约变更（D6）：收紧可自动，放宽（增加预算/次数）需用户确认，除非是恢复到默认值。
5. 终止事件进 `work-ledger` 的生命周期与 `acceptance-gate` 的 report；不新增 Work 状态。

**理由**

MAST 的「未意识到终止条件」12.4%、「过早终止」6.2% 说明终止是独立失败面 [R46]；TheAgentCompany 约 30% 完成率说明长任务需要预算与诚实报告 [R64]；ImpossibleBench 显示显式允许放弃能显著降低作弊（54%→9%）[R30]。如果系统没有「可以停下并说没做到」的合法路径，模型就会用假完成或规范游戏来「成功」。A2A 的 `input-required` 也说明等待/中断是协议的一等状态 [R11]。

**依据**

[R46] 终止相关失败模式；[R30] 放弃许可降低作弊；[R64] 自主完成率约 30%；[R10] stall 计数；[R11] input-required；[R9] retry/超时；[K4:51] 预算与权限受控。

**反面证据与应对**

- 预算可能截断本来能完成的任务：默认值可配置，后台任务可长；预算耗尽先 `AskUser`（可配置），不是立即杀；报告区分「预算中止」与「失败」。
- 用户不喜欢「做不到」：诚实中止比假完成好；UI 给出已获得的部分证据与下一步建议；指标 M8 单独报告诚实中止率与误中止率。
- PM 可能滥用 abort 逃避困难：abort 必须带原因与证据，PM 不能改 verdict；误中止率进评测；用户可重开（同版本新 Run）。
- 停滞检测可能误判（长时间工具调用）：停滞以「无新证据/无状态变化」计，不以墙钟单独计；长任务有心跳事实。

**被否决的备选**

- 固定轮数硬停：与任务复杂度无关。
- 让模型自己决定何时停：自报完成不可信。
- 无限预算：成本失控，且鼓励蛮力。
- 直接杀进程不写状态：重启后无法恢复，违反 [K4:51]。
- 把 abort 记成 Failed：混淆「未做到」与「做错了」，污染指标。

### D9 漂移检测：条款 ID + 计划审计 + 假设反驳

**决策**

1. 每次模型请求都从 `work-ledger` 读取当前契约，生成规范投影；投影包含 `contractVersion`、`contractHash`、条款 ID、目标、硬非目标、Gate 验收项、终止条件。不能依赖上一次请求的记忆或摘要。
2. PM 计划必须引用条款 ID：`PlanProposal { steps[].serves_criteria: Vec<CriterionId>, respects_non_goals: Vec<ClauseId> }`。确定性 `PlanAudit` 检查：
   - 引用不存在的条款 → `DRIFT_UNKNOWN_CLAUSE`；
   - 计划步骤与硬非目标冲突 → `DRIFT_NON_GOAL_CONFLICT`；
   - 计划遗漏所有 Gate 条款 → `DRIFT_UNCOVERED_CRITERIA`；
   - 计划声称完成但无 gate outcome → `DRIFT_UNVERIFIED_CLAIM`；
   - 计划使用的 oracle 与冻结 oracle 不一致 → `DRIFT_ORACLE_MISMATCH`。
3. 漂移类型与通知：
   | 类型 | 检测 | 通知 |
   |---|---|---|
   | 目标漂移 | 用户消息分类器 + 目标文本 diff；ChangeRequest | PM + 用户（若 fork/loosen 则 ActionNeeded） |
   | 验收标准漂移 | 计划/提交中的 criterion 指纹与当前版本不一致；gate 发现旧版本 outcome | PM；若阻塞则用户 |
   | 假设漂移 | fact-store 反驳、Worker unknown、环境变化 | PM；若影响 Gate 或能力则用户 |
   | 范围漂移 | 权限预检发现硬非目标违规 | PM + 用户（Blocked） |
   | 终止漂移 | 预算/停滞接近阈值 | PM（Info），耗尽时用户 |
4. 通知分级：`Info` 只进契约 changelog/工作日志；`ActionNeeded` 进用户可操作卡片；`Blocked` 立即阻塞并说明选项。只有后两者打断；`Info` 批量汇总。
5. 假设反驳：`fact-store` 发出 `AssumptionRefuted`；契约把相关条款标 `AssumptionStatus::Refuted`，受影响 Gate 条款变 `Blocked` 或 `NeedsClarification`，已有 outcome 不删除但不再满足当前契约；生成 `ContractDriftEvent`。
6. 压缩后恢复：`context_checkpoint` 中的契约投影带哈希；恢复时若哈希与当前版本不符或过期，丢弃 checkpoint 投影并从 ledger 重载，不使用摘要中的旧契约。
7. 检测器以确定性规则为主；模型可以提议漂移，但不能单独定罪。每条漂移事件带证据引用与规则码。

**理由**

多轮与意图变化会显著降低性能：evolving intent 的函数切换最差 [R42]，IntentFlux 准确率从 0.476 降到 0.384 [R41]，goal drift 普遍存在 [R43]，指令稳定性在 8 轮内下降 [R44]，多轮整体下降 39% [R45]，SycEval 报告 58.19% 谄媚 [R58]。这些证据说明「靠历史上下文保持目标」不可靠，必须每次重新注入并做条款级审计。MAST 的「不遵守规格」11.8% 也支持计划必须显式对齐条款 [R46]。复杂度陷阱提醒摘要会隐藏失败证据 [R63]，所以投影要保留条款 ID 与失败原因，而不是只给摘要。

**依据**

[R41][R42][R43][R44][R45][R58] 意图/指令漂移；[R46] 规格不遵守；[R63] 摘要丢证据；[K1] `work_context.rs` 的 checkpoint 与 policy version；[K4:42] 外部文本是数据；[K4:50] 旧结果不能盖新版本。

**反面证据与应对**

- 确定性检查只能抓结构漂移，抓不到语义漂移：语义漂移由用户消息分类 + ChangeRequest 处理；模型提议只作为信号；高风险变更仍需用户确认。
- 通知过多会烦：严格分级，Info 不打断；每个 Work 的通知预算；用户可静音 Info。
- 计划引用条款 ID 增加 PM 负担：投影直接给 ID；PM 只需引用，不需要自己生成；工具调用 schema 强约束。
- 误报可能阻塞正常执行：`DRIFT_*` 默认 ActionNeeded 而非 Blocked，只有非目标冲突/无证据声明才 Blocked；误报率进指标 M6。
- 压缩恢复可能拿不到当前版本（离线/锁）：恢复失败则拒绝继续执行，要求重载，不能带旧契约跑。

**被否决的备选**

- 只在系统提示里写「不要偏离目标」：无检测、无证据。
- PM 自检：PM 有执行偏向，且看不到自己的漂移。
- 只用 LLM judge 检测漂移：偏差与不可复现，且成本高。
- 不通知用户，只内部纠正：目标变更必须用户拍板。
- 把契约塞进长上下文不重注入：多轮证据表明会漂。

### D10 持久化：work-ledger v3 增量字段，不新增 WorkStore

**决策**

1. 由 `work-ledger` 持久化，`goal-contract` 不直接做 IO。文档 `version` 从 2 升到 3，新增可选的 `contracts` 映射（按 `work_uid`），以及 `WorkHeader.contract: Option<ContractRef>`；现有 `works`/`records` 字段保持不变，`#[serde(default)]` 保证旧文档可读。
2. 旧版本保留：`ContractVersion` 按 `work_uid` 存，默认保留最近 64 版；更早的版本转为只读归档引用（`archiveRef` + 哈希），归档文件由 work-ledger 管理，不参与当前判定。历史版本不能删除到无法解释旧 verdict。
3. 迁移：v2→v3 是加法迁移；为每个 Work 写 `contract = None`（Legacy 模式），不重写 `runs`/`records`；`ensure_works_migrated` 继续保留 `records` 镜像。迁移前备份，失败可回滚。
4. 旧二进制拒绝：按 `WORK-DOMAIN-MODEL` §8 的既有模式，旧二进制遇到文档 `version=3` 应拒绝并用备份导入回滚；不能静默降级或丢弃新字段。新二进制读取 `version=2` 时按 Legacy 模式工作。
5. 旧 Run 记录：每条 Run 的 outcome 记录 `judged_under_contract_version` 与 `contract_hash`；新版本不修改旧记录。旧 Run 的 `Passed` 只在其原版本下有效，不能用于新版本验收。
6. `UserAcceptedUnverified` 记录契约版本、哈希、未验证条款与用户 waiver；它是独立终态，不等于 `Accepted`。
7. JSON 写入必须走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`）；契约哈希基于规范化字节；禁止用 `serde_json` 直接写盘。文档初始 `version` 与 `WORK_RECORD_VERSION` 是两个概念：后者是 Run 记录 schema 版本（当前为 1），不要混用。
8. 当前指针只在 `WorkHeader.contract`；`contracts` 中的完整版本是内容，不是第二权威。CAS 以 header 的 `contract.version` 为期望值，避免并发覆盖。

**理由**

模块定义明确把「契约的持久化与状态机」划给 `work-ledger`。当前 Work 文档已是 v2，`ensure_works_migrated` 处理 v1→v2 并保留 `records` 双读窗口；沿用同一模式最安全。新增独立 WorkStore 会造成两个权威、双写不一致、回滚困难。用户要求已落盘数据必须迁移、版本化、可回滚；加法迁移 + 备份 + 旧二进制拒绝是已有验证过的路径 [K1]。provenance/版本化证据也支持「旧版本可追溯」[R34][R35]；A2A 的 artifact 版本说明协议层需要版本引用 [R11]。

**依据**

[K1] v1→v2 迁移、`check_record_version` 旧二进制拒绝、header 唯一权威；[K6] `kiana-json` 与 crate 分层；[K7] `WORK_RECORD_VERSION=1`、文档 `version=2`、`ensure_works_migrated`；[R34] 增量/全量一致性；[R11] 版本化 artifact；[R35] provenance。

**反面证据与应对**

- 文档会变大：历史有界（64 版），旧版归档；契约字段只存必要文本，不存模型原始思维链。
- v3 迁移有风险：加法字段、`serde(default)`、备份/恢复演练、golden 字节测试；影子模式先跑。
- 旧二进制拒绝会阻止回退：回退前导出新 Work 的契约与证据；恢复 v2 备份；文档写清回滚步骤。
- 归档可能丢：归档有哈希，缺失时当前版本仍可用，但旧 verdict 解释受影响；监控归档完整性。
- 64 版可能不够：可配置；超出时提示用户归档或 fork，不静默删除。
- `WORK_RECORD_VERSION` 与文档 `version` 混淆：代码注释与测试明确区分，迁移测试覆盖两者独立变化。

**被否决的备选**

- 新建 `WorkContractStore`：双权威、双写、回滚复杂，违反模块边界。
- 契约存在会话 JSON/附件里：压缩与清理会丢，无法审计。
- 原地覆盖 `WorkHeader.acceptance_criteria`：旧 Run 无法解释。
- 每次全量保留所有版本：存储无界，性能不可控。
- 迁移时重写全部 Work：风险高、不可回滚，且没有必要。

### D11 三个协议对象：澄清、契约批准、权限批准

**决策**

1. 三个独立对象、独立 schema、独立 UI，不合并成一个「确认」按钮：
   - `ClarificationRequest`：问信息，选项/默认/为什么影响验收；回答变成事实与新契约版本。
   - `ContractApproval`：冻结、放松验收、移除硬非目标、扩大能力；包含版本、diff、受影响的验收项与证据、能力 delta、推荐项。
   - `PermissionApproval`：某次工具调用的授权；包含工具、参数摘要、范围、过期时间；由 `approval-center` 处理。
2. 快速通道：低风险、只读/分析型、无能力扩张、无硬非目标的 Work，审计通过后可自动冻结；但契约卡片仍可见，验收仍独立执行，不能跳过 gate。高风险或涉及写操作/外发/生产/删除的，必须显式批准。
3. 任何「放松」都不自动：删验收项、降阈值、删硬非目标、扩大能力、延长预算，必须 `ContractApproval`。任何「加严」可自动，但要在 changelog 显示。
4. 用户可编辑草案：在批准前可改条款文本、oracle、Gate/Advisory、非目标 enforcement；编辑后重新编译/审计，批准哈希以最终草案为准。
5. 待批准时 Work 可处于 `Open` 或 `Running`，但 `ContractStatus::AwaitingApproval` 阻止开始有副作用的 Run；只读调查可以继续（若策略允许），但不得产出可被验收的交付。PM 不能绕过。
6. 同一助手：所有对象内联展示；问题、diff、权限请求都在当前会话；用户可以展开原文、查看条款 ID；不需要切换页面或重新描述背景。

**理由**

把「我不确定你要什么」「你是否接受这个成功定义」「你是否允许这次操作」混成一个批准，会让用户无法判断风险，也会让系统在错误层面获得授权。Claude Code 把计划批准与工具权限分开 [R4][R5]；Kiro 的 Quick Spec 跳过审批门是反面教材 [R16]；Progent 的运行时策略更新需要约束 [R39]；A2A 把 input-required 作为独立协议状态 [R11]。分开后，澄清可以低摩擦，契约批准必须可见，权限批准可短时有效。

**依据**

[R4] 计划批准；[R5] 提问与权限工具分开；[R16] Quick Spec 的门禁缺口；[R39] 策略更新需约束；[R11] input-required；[R1] 答案写回；[K4:7] 同一助手；[K4:51] 只在拍板时打断。

**反面证据与应对**

- 三次确认会烦：只有语义变更/扩张才需要契约批准；权限批准沿用现有机制；澄清有预算；快速通道覆盖低风险。
- 用户可能不看 diff 直接点同意：高风险项用摘要 + 影响条款 + 证据失效提示；记录批准人与哈希；抽样审计；不能完全避免，标为风险 R2。
- 自动冻结可能冻结坏契约：只对低风险、无扩张、审计全绿；Gate 仍独立；用户可随时修订。
- 待批准阻塞太久：显示默认动作与截止时间（可配置），但不静默批准；后台任务可暂停而不是失败。
- 三个对象的 UI 复杂：共用卡片组件与一致的状态语义（Info/ActionNeeded/Blocked），但字段与按钮不同。

**被否决的备选**

- 一个「确认」按钮包办三件事：授权粒度错误，用户不知道自己在同意什么。
- 所有契约都人工批准：低风险任务仪式过重。
- 所有契约都自动批准：放松验收/扩大能力会静默发生。
- 权限批准由 PM 代签：越权。
- 澄清与契约批准合并：回答问题不等于接受成功定义。

### D12 影子模式起步，只对新 Work 生效

**决策**

1. 功能开关 `work_contract_v1` 默认关闭。影子模式：对新 Work 编译、审计、存契约、生成投影，但 gate 仍走旧路径；只记录不改变行为。
2. 影子期收集：编译错误率、审计 finding 分布、Gate 可判定率、澄清次数/答案是否改变行动、契约投影 token、用户修改率。达到阈值后进入强制模式。
3. 强制模式只对开关后新建的 Work 生效；旧 Work 保持 Legacy，不追溯、不迁移语义。用户明确选择「升级此 Work」时才走 amend（可能需要 fork）。
4. 迁移与开关独立：v3 文档迁移可以先于功能开关；迁移本身不改变验收行为。
5. 提升门槛：确定性测试全绿；v2→v3 迁移 dry-run 零失败；影子期无 P0 数据损坏；契约编译错误率 ≤10%；Gate 可判定率 ≥80%；over-ask ≤10%。未达标不提升，继续影子或收缩范围。
6. 回滚：关闭开关立即回到旧路径；v3 数据保留但新 Work 的契约不参与判定；回滚前导出新 Work；必要时恢复迁移前备份。回滚演练必须做。
7. 评测独立：模块价值用 A/B（三臂 + 契约消融），不拿影子期的自报指标当结论。

**理由**

契约编译是新能力，错误会直接影响验收与权限，不能大爆炸。用户要求「先做单 PM 单 Worker、预算与权限受控，验证真实入口，再决定并行」，影子模式符合这个谨慎路径 [K4:51]。OpenAI 的测试审计说明验收本身可能错 [R47]，先把契约当观测对象而不是立即当权威，能降低系统性风险。当前代码已有 feature/策略版本与迁移模式，可复用。

**依据**

[K4:51] 先验证再扩展；[R47] 验收可能错；[K6] 分层与固定 crate 契约；[K1] 迁移/回滚先例；G7/G16/G17/G21（缺少直接实证，故需 A/B）。

**反面证据与应对**

- 影子期会拉长交付：时间盒（例如 2 个迭代），指标达标即提升；不无限影子。
- 影子与强制行为不一致会掩盖问题：影子期也跑 gate 的 dry-run（不写 verdict），比较差异；差异进日志。
- 开关长期存在会变技术债：提升后删除开关或标为 deprecated；迁移完成即清理。
- 只对新 Work 生效会让新旧体验分裂：明确标注模式；旧 Work 可手动升级；指标按模式分组，不混合。
- 回滚可能丢新契约：导出 + 备份 + 版本化；接受「新 Work 在回滚后需重新创建」的代价。

**被否决的备选**

- 直接全量强制：错误契约会影响所有 Work。
- 只做原型不落地：无法验证真实入口。
- 影子期改数据：无法干净回滚。
- 对旧 Work 追溯迁移：旧证据无法解释，风险高。
- 开关永不删除：技术债与行为分叉。

### 六个关键问题的直接回答

**(a) 何时停下来澄清，何时带显式假设继续，且不破坏「一直在和同一个助手说话」？**

只有 T1-T6 触发且 `ask_score` 过阈值、预算未耗尽时，才阻塞式提问；否则写显式假设，带默认值、置信度、复核触发条件，继续执行。提问是同一会话中的内联消息，不是独立向导；用户可「按默认继续」。预算耗尽仍属 Critical 的冲突转 `ContractApproval`，不静默。见 D3、D11。

**(b) 验收标准如何变成可判定项并绑定到具体产物版本？不可判定如何强制 Unverified？**

每条验收是有 ID 的 `AcceptanceCriterion`，带 `OracleKind`、`Decidability`、`CheckSpec`、`ArtifactSelector`、`EvidenceRequirement`、`fingerprint`。Passed 需要检查执行 + 成立 + 五元组匹配（条款指纹、产物摘要、环境指纹、验收源摘要、检查器版本）。四态中只有 `Decidable` 且检查成立可 Passed；`NeedsClarification`/`Assumed`/`Blocked`/`LegacyUnstructured` 一律 Unverified，空标准/未检查也 Unverified。见 D4、D5。

**(c) 契约版本如何裁决旧 Run/旧证据？是否必须重验？**

Run 开始时钉住版本；新版本在 Run 边界生效，不追溯。旧 Run 记录 `judged_under_contract_version`，其 verdict 只在原版本下有效。证据复用不看版本号，看五元组：全匹配可复用；任一不匹配必须重验；不能重验则 Unverified。修改测试/CI/检查器源、产物、环境都会触发重验。见 D5、D6、D10。

**(d) 非目标/禁止动作如何同时进入提示词和能力集？**

Hard 非目标必须至少有一条 `CapabilityRule`，由 `kiana-permissions` 执行（Deny/Ask/Allow，Deny 优先），并在投影中标注「已能力强制」；无规则的 Hard 是 Critical 审计失败。Advisory 可以只进提示词，但必须标注「仅提示」。非目标与验收冲突在冻结前暴露；扩大能力需 `ContractApproval`。见 D7。

**(e) 修改当前 Work 还是新建 Work？用户看到什么？**

按 D6 表：同一成功定义下的补充/加严 → amend（自动，新版本）；放松/删约束/扩能力 → amend + 审批；换目标/换交付物/成功定义改变/已接受后变更 → fork 新 Work；不确定 → 二选一问题。用户看到内联 diff 卡片：「修订 / 新建」，含受影响验收项、需重验证据、推荐项与理由；PM 不能代选。见 D6、D11。

**(f) 如何发现目标漂移、验收标准漂移、隐式假设？**

每次请求重注入契约；PM 计划必须引用条款 ID，`PlanAudit` 确定性检查未知条款、非目标冲突、未覆盖 Gate、无证据完成声明、oracle 不一致。`fact-store` 的假设反驳、Worker unknown、环境变化触发 `ContractDriftEvent`。通知分 Info/ActionNeeded/Blocked，只有后两者打断。压缩恢复校验契约哈希，不信任摘要。见 D9。

## 数据结构与接口草图（Rust 风格伪代码即可）

以下类型放在新 crate `kiana-work-contract`，只依赖 `kiana-json`、`serde`、`sha2`、`thiserror`、`uuid`；不依赖 `kiana-session`，避免循环。所有落盘/模型/协议 JSON 走 `kiana-json` 规范化；下面的序列化 derive 只是形式。

```rust
// ---------- 当前状态（由 work-ledger 持有，header 只存引用） ----------

pub struct ContractState {
    pub schema_version: u32,                 // 1
    pub mode: ContractMode,                  // Legacy | V1
    pub current: Option<ContractRef>,
    pub pending: Option<ContractRef>,
    pub history: Vec<ContractVersionRef>,    // 最新在前，最多 64
    pub clarifications: Vec<ClarificationRecord>,
    pub last_change: Option<ChangeRecord>,
}

pub enum ContractMode { Legacy, V1 }

pub struct ContractRef {
    pub contract_id: String,
    pub version: u32,
    pub hash: String,
    pub status: ContractStatus,
}

pub enum ContractStatus {
    Draft,
    AwaitingClarification,
    AwaitingApproval,
    Frozen,
    Superseded,
    Withdrawn,
}

pub struct ContractVersionRef {
    pub version: u32,
    pub hash: String,
    pub status: ContractStatus,
    pub frozen_at_ms: Option<u64>,
    pub archive_ref: Option<String>,
}

// ---------- 契约版本（不可变） ----------

pub struct ContractVersion {
    pub schema_version: u32,
    pub contract_id: String,
    pub work_uid: String,
    pub version: u32,
    pub status: ContractStatus,
    pub objective: Objective,
    pub non_goals: Vec<NonGoal>,
    pub hard_constraints: Vec<HardConstraint>,
    pub assumptions: Vec<Assumption>,
    pub criteria: Vec<AcceptanceCriterion>,
    pub termination: TerminationConditions,
    pub evidence_policy: EvidencePolicy,
    pub capability_policy: CapabilityPolicy,
    pub source: ContractSource,
    pub supersedes: Option<u32>,
    pub change: ChangeRecord,
    pub compiler_version: String,
    pub audit_version: String,
    pub hash: String,
    pub frozen_at_ms: Option<u64>,
}

pub struct ContractSource {
    pub kind: ContractSourceKind,
    pub message_refs: Vec<String>,
    pub nl_text: String,
}

pub enum ContractSourceKind {
    UserMessage,
    ClarificationAnswer,
    Amendment,
    ForkCopy,
    Migration,
    TaskTool,
}

pub struct NlSource {
    pub text: String,
    pub message_ref: Option<String>,
    pub captured_at_ms: u64,
}

pub struct Objective {
    pub id: ClauseId,
    pub statement: String,
    pub nl_source: NlSource,
}

pub struct NonGoal {
    pub id: ClauseId,
    pub statement: String,
    pub enforcement: NonGoalEnforcement,
    pub capability_rules: Vec<CapabilityRule>,
    pub nl_source: NlSource,
}

pub enum NonGoalEnforcement { Hard, Advisory }

pub struct HardConstraint {
    pub id: ClauseId,
    pub statement: String,
    pub kind: ConstraintKind,
    pub check: Option<CheckSpec>,
    pub nl_source: NlSource,
}

pub enum ConstraintKind { Capability, Environment, Artifact, Process, Policy }

pub struct Assumption {
    pub id: ClauseId,
    pub statement: String,
    pub basis: AssumptionBasis,
    pub confidence: u8,                       // 0-100
    pub review_trigger: String,
    pub invalidated_by: Vec<String>,
    pub status: AssumptionStatus,
}

pub enum AssumptionBasis { UserAnswer, RepositoryFact, Convention, CompilerInference }
pub enum AssumptionStatus { Open, Confirmed, Refuted, Waived }
```

```rust
// ---------- 验收条款与证据 ----------

pub struct AcceptanceCriterion {
    pub id: CriterionId,
    pub statement: String,
    pub nl_source: NlSource,
    pub gate: GateClass,
    pub oracle: Oracle,
    pub decidability: Decidability,
    pub check: Option<CheckSpec>,
    pub evidence: EvidenceRequirement,
    pub expected: ExpectedOutcome,
    pub calibration: Calibration,
    pub artifact_selector: ArtifactSelector,
    pub depends_on: Vec<CriterionId>,
    pub fingerprint: String,                  // 语义字段规范化后的哈希
}

pub enum GateClass { Gate, Advisory }

pub struct Oracle {
    pub kind: OracleKind,
    pub spec_ref: Option<String>,             // formal spec / rubric id
}

pub enum OracleKind {
    ExactValue,
    ExecutableAssertion,
    FormalSpec,
    Metamorphic,
    HumanReview,
    None,
}

pub enum Decidability {
    Decidable,
    NeedsClarification { request_id: String },
    Assumed { assumption_id: ClauseId },
    Blocked { reason: UnverifiedReason },
}

pub struct CheckSpec {
    pub runner: CheckRunner,
    pub source_digest: Option<String>,
    pub timeout_ms: u64,
    pub repeat: u8,
}

pub enum CheckRunner {
    Builtin { family: String, args: Vec<String> },
    Command { argv: Vec<String>, cwd: String, env_allowlist: Vec<String> },
    TestSuite { argv: Vec<String>, base_revision: String },
    Human { rubric_ref: String },
}

pub struct EvidenceRequirement {
    pub unit: EvidenceUnit,
    pub source: EvidenceSource,
    pub repeat: u8,
    pub environment: EnvRequirement,
    pub must_show: Vec<String>,
}

pub enum EvidenceUnit { CommandRun, FileSnapshot, TestReport, HumanAttestation }
pub enum EvidenceSource { Worker, Gate, User, ExternalCi }

pub struct EnvRequirement {
    pub os_arch: bool,
    pub toolchains: Vec<String>,
    pub env_vars: Vec<String>,                // 只记录白名单，值哈希
    pub workdir: bool,
    pub lockfiles: Vec<String>,
}

pub struct ExpectedOutcome {
    pub exit_code: Option<i32>,
    pub stdout_contains: Vec<String>,
    pub artifact_digest: Option<String>,
}

pub struct Calibration {
    pub no_op_baseline: Option<NoOpBaseline>,
    pub non_discriminating: bool,
}

pub struct NoOpBaseline {
    pub revision: String,
    pub passed: bool,
    pub observed_at_ms: u64,
}

pub struct ArtifactSelector {
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub include_untracked: bool,
    pub base: BaseRevision,
}

pub enum BaseRevision { BaseCommit, RunStart, Worktree }
```

```rust
// ---------- 判定结果（append-only，由 acceptance-gate 写） ----------

pub struct CriterionOutcome {
    pub work_uid: String,
    pub run_id: String,
    pub contract_version: u32,
    pub contract_hash: String,
    pub criterion_id: CriterionId,
    pub criterion_fingerprint: String,
    pub verdict: CriterionVerdict,
    pub reason: UnverifiedReason,
    pub evidence_refs: Vec<String>,
    pub artifact_digest: Option<String>,
    pub env_fingerprint: Option<String>,
    pub acceptance_source_digest: Option<String>,
    pub checker: CheckerId,
    pub observed_at_ms: u64,
    pub reused_from: Option<String>,
}

pub enum CriterionVerdict { Passed, Failed, Unverified }

pub enum UnverifiedReason {
    NoOracle,
    NeedsClarification,
    Assumed,
    EvidenceMissing,
    EvidenceUnverifiable,
    EvidenceDigestMismatch,
    ArtifactNotBound,
    EnvironmentChanged,
    CheckerError,
    CriterionNotDiscriminating,
    LegacyUnstructured,
    BudgetExhausted,
    AcceptanceSourceModified,
}

pub struct CheckerId {
    pub name: String,
    pub version: String,
}

// ---------- 澄清 ----------

pub struct ClarificationRequest {
    pub id: String,
    pub work_uid: String,
    pub contract_version: u32,
    pub trigger: ClarificationTrigger,
    pub question: String,
    pub why_it_matters: String,
    pub options: Vec<ClarificationOption>,
    pub free_text_allowed: bool,
    pub blocking: bool,
    pub default_action: ClarificationDefault,
    pub impact: Impact,
    pub uncertainty: u8,
    pub irreversibility: Impact,
    pub answerability: u8,
    pub asked_at_ms: u64,
}

pub struct ClarificationOption {
    pub id: String,
    pub label: String,
    pub consequence: String,
    pub recommended: bool,
}

pub enum ClarificationTrigger {
    UndeterminedSuccess,
    NonGoalConflict,
    MissingOracle,
    IrreversibleAction,
    ChangeClassAmbiguous,
    AssumptionRefuted,
}

pub enum ClarificationDefault { ProceedWithAssumption, Stop, NoDefault }
pub enum Impact { Low, Medium, High }

pub struct ClarificationRecord {
    pub request_id: String,
    pub work_uid: String,
    pub question_hash: String,
    pub answer: String,
    pub answered_by: String,
    pub answered_at_ms: u64,
    pub applied_contract_version: Option<u32>,
    pub scope: String,                        // work | user-preference
}
```

```rust
// ---------- 变更、能力、终止 ----------

pub struct ChangeRequest {
    pub id: String,
    pub work_uid: String,
    pub base_version: u32,
    pub kind: ChangeKind,
    pub statement: String,
    pub source: ChangeSource,
    pub patch: Option<ContractPatch>,
}

pub enum ChangeKind {
    Reveal,
    Tighten,
    Loosen,
    AddConstraint,
    RemoveConstraint,
    ChangeCriterion,
    ChangeObjective,
    FunctionSwitch,
    Retry,
    MetadataOnly,
    Unknown,
}

pub enum ChangeSource { UserMessage, ClarificationAnswer, FactRefutation, PmProposal }
pub enum ChangeClass { Amend, Fork, Ask }

pub struct ChangeDecision {
    pub class: ChangeClass,
    pub reason: String,
    pub requires_approval: bool,
    pub affected: Vec<CriterionId>,
    pub invalidates: Vec<CriterionId>,
    pub recommended_option: String,
}

pub struct ContractPatch {
    pub set_objective: Option<String>,
    pub add_criteria: Vec<AcceptanceCriterion>,
    pub remove_criteria: Vec<CriterionId>,
    pub add_non_goals: Vec<NonGoal>,
    pub remove_non_goals: Vec<ClauseId>,
    pub capability_changes: Vec<CapabilityRule>,
    pub termination: Option<TerminationConditions>,
}

pub struct CapabilityPolicy {
    pub default_effect: PolicyEffect,
    pub unknown_tool_effect: PolicyEffect,
    pub rules: Vec<CapabilityRule>,
    pub policy_version: u32,
}

pub enum PolicyEffect { Inherit, Allow, Deny, RequireApproval }

pub struct CapabilityRule {
    pub id: String,
    pub effect: PolicyEffect,
    pub tool: String,
    pub params: Vec<ParamConstraint>,
    pub source_non_goal: Option<ClauseId>,
    pub reason: String,
}

pub enum ParamConstraint {
    PathGlob(String),
    CommandPrefix(Vec<String>),
    Domain(String),
    Exact(String),
}

pub struct TerminationConditions {
    pub success: SuccessCondition,
    pub max_attempts: u32,
    pub max_wall_ms: u64,
    pub max_tokens: u64,
    pub stall: StallPolicy,
    pub on_budget_exhausted: TerminalAction,
    pub on_impossible: TerminalAction,
}

pub enum SuccessCondition { AllGateCriteria, AnyKeyGateCriterion }
pub struct StallPolicy { pub max_steps_without_new_evidence: u32, pub action: TerminalAction }
pub enum TerminalAction { AbortUnverified, AskUser, ExtendBudgetOnce }
```

```rust
// ---------- 审计、投影、编译接口 ----------

pub struct ContractAudit {
    pub findings: Vec<AuditFinding>,
    pub can_freeze: bool,
    pub audit_version: String,
}

pub struct AuditFinding {
    pub code: AuditCode,
    pub severity: Severity,
    pub clause: Option<String>,
    pub message: String,
}

pub enum Severity { Info, Low, High, Critical }

pub enum AuditCode {
    MissingObjective,
    GateWithoutOracle,
    HardNonGoalWithoutRule,
    NonGoalCriterionConflict,
    DuplicateClauseId,
    DanglingClauseRef,
    SuccessRefMissing,
    ArtifactSelectorMissing,
    EvidenceRequirementMissing,
    DuplicateCriterionFingerprint,
    NoOpCalibrationMissing,
    AssumptionTriggerMissing,
    LegacyUnstructured,
    CapabilityRuleNotExpressible,
}

pub enum ViewPurpose { Pm, Worker, UserCard, Audit }

pub fn project_contract(
    contract: &ContractVersion,
    purpose: ViewPurpose,
    max_bytes: usize,
) -> String;

pub trait ContractProposer {
    fn propose(&self, input: &CompileInput) -> Result<ContractDraft, ContractError>;
}

pub struct ContractCompiler<P: ContractProposer> {
    proposer: P,
}

impl<P: ContractProposer> ContractCompiler<P> {
    pub fn compile(&self, input: CompileInput) -> Result<CompiledContract, ContractError>;
    pub fn audit(&self, compiled: &CompiledContract) -> ContractAudit;
    pub fn freeze(
        &self,
        compiled: CompiledContract,
        approval: ContractApproval,
    ) -> Result<ContractVersion, ContractError>;
}

pub struct ContractApproval {
    pub approved_hash: String,
    pub approved_by: String,
    pub approved_at_ms: u64,
    pub scope: ApprovalScope,
}

pub enum ApprovalScope { Freeze, Loosen, CapabilityExpansion, Waiver }

pub trait ContractPersistence {
    fn load_state(&self, work_uid: &str) -> Result<Option<ContractState>, ContractError>;
    fn compare_and_swap(
        &self,
        work_uid: &str,
        expected_version: u32,
        next: ContractState,
    ) -> Result<(), ContractError>;
}

pub enum ContractError {
    InvalidDraft(String),
    NotAuditable(String),
    ApprovalHashMismatch,
    CapabilityExpansionWithoutApproval,
    StaleVersion { expected: u32, actual: u32 },
    Persistence(String),
}
```

**不变量**（必须由测试证明）：

- I1 哈希只覆盖语义字段，键序无关；同一契约重复计算字节一致。
- I2 版本单调递增，`supersedes` 指向前一版；条款 ID 不复用，删除有 tombstone。
- I3 只有 `Decidable` + 检查执行 + 成立 + 五元组匹配才允许 Passed。
- I4 每条 Gate 条款有 oracle 与检查，或有显式 `Blocked`；Blocked 不能冻结为可自动接受的契约。
- I5 每条 Hard 非目标有至少一条可表达的能力规则；未知工具在相关域默认 Deny。
- I6 能力扩张必须带 `ApprovalScope::CapabilityExpansion` 的批准；收紧不需要。
- I7 旧 `CriterionOutcome` 永不修改；新结果用新记录，`reused_from` 指向旧记录。
- I8 投影有界、XML 转义、带版本/哈希/条款 ID，来源为 `user_data`。
- I9 Legacy 模式不产生契约，也不因缺少契约而 Passed；Contract 模式不回退到旧字符串默认。
- I10 增量验收结果等于全量复验结果（在同一五元组下）。

## 与其他模块的接口

| 模块 | 方向 | 接口/数据 | 约束 |
|---|---|---|---|
| `work-ledger` | goal-contract → ledger | `ContractState`、`ContractVersion`、`freeze`、`compare_and_swap` | ledger 是唯一持久化者；header 是当前指针唯一权威；不新增 WorkStore；写入走 `kiana-json` |
| `work-ledger` | ledger → goal-contract | 当前 `ContractRef`、文档 revision、迁移结果、`ContractChanged` | 契约不缓存为第二权威；每次判定前读当前版本 |
| `pm-orchestrator` | contract → PM | `project_contract(Pm)` 只读视图：目标、硬非目标、Gate 条款 ID、终止条件、假设 | PM 不能改契约、不能冻结、不能放宽验收、不能扩能力 |
| `pm-orchestrator` | PM → contract | `ChangeRequest`、`PlanProposal { steps[].serves_criteria }` | PM 只能提议；计划必须引用条款 ID；变更由规则分类 |
| `acceptance-gate` | contract → gate | `AcceptancePlan { contract_version, contract_hash, criteria, frozen_sources }` | gate 不能新增条款；只能按冻结的 oracle/expected 判定 |
| `acceptance-gate` | gate → ledger/contract | `CriterionOutcome`（append-only）、`WorkAcceptanceDecision` 引用版本/哈希 | 只有 gate 能写 verdict；契约不能声明 Passed；旧 outcome 不改 |
| `approval-center` | contract → approval | `ClarificationRequest` 升级、`ContractApproval`、`CapabilityExpansionRequest` | 权限批准是独立对象；契约批准不能代替工具授权 |
| `approval-center` | approval → contract | `ApprovalRecord { approved_hash, scope, approved_by }` | 批准哈希必须匹配待批准草案；过期/不匹配拒绝 |
| `context-builder` | contract → builder | `project_contract(Pm/Worker/UserCard)` | 只读、有界、`source="user_data"`；不把契约当系统指令；哈希校验 |
| `fact-store` | facts → contract | `AssumptionRefuted`、`FactVersion`、`EnvironmentChanged` | 契约只存假设引用与状态，不复制事实；反驳触发漂移事件 |
| `fact-store` | contract → facts | 假设查询、条款证据引用 | 不把假设写成事实；用户答案可作为事实来源 |
| `kiana-permissions` | contract → permissions | `CapabilityPolicy` → 会话级 `PermissionRule` | permissions 是执行权威；契约只提供策略数据；Deny 优先 |
| `kiana-permissions` | permissions → contract | 违规事件、`Ask` 请求、策略表达失败 | 不能表达的硬非目标在冻结前审计失败 |
| `worker-delegation` / `worker-runtime` | contract → worker | `CriterionView`、证据要求、产物选择器 | Worker 只能交观察/证据；不能提供 oracle/expected/verdict |
| `worker-delegation` / `worker-runtime` | worker → gate | 原始日志、文件、命令结果、unknown 项 | 回执带结论/证据定位/适用版本/未知项；未知项映射到假设 |
| `kiana-interactive` / `rpc-print` | contract → UI | 三类协议对象、契约卡片、diff、changelog | UI 不实现业务规则；同一会话内联；不新增规格向导 |
| `kiana-evals` | eval → contract | 导出契约版本、Gate 条款、outcome、reason code | 评测使用独立验收；不以 PM 自报为 ground truth |
| memory | memory → contract | 候选目标/约束/偏好（只读建议） | 不得静默写契约；必须用户确认；标注来源 |

**时序（文字版）**：

1. **创建 Work。** 用户消息 → `ContractDraft`（模型）→ `compile`（ID/指纹/哈希）→ `audit` → 若有阻塞歧义则 `ClarificationRequest`（同一会话）→ 若需批准则 `ContractApproval` → `freeze`（哈希校验）→ `work-ledger` CAS 写入 v3 文档与 header 引用 → `pm-orchestrator` 获得只读契约视图。
2. **执行与验收。** PM 计划引用条款 ID → `PlanAudit` → Worker 执行并交证据 → `acceptance-gate` 读取冻结 oracle/expected，在基线验收源上运行检查 → 写 `CriterionOutcome`（append-only）→ `verify_work` 按版本/哈希聚合 → `work-ledger` 记录 lifecycle 与 verdict。任何证据缺失/不匹配/未检查 → Unverified。
3. **变更。** 用户新消息 → `ChangeRequest` → 确定性 diff + 模型提议 → `ChangeDecision`（Amend/Fork/Ask）→ 需批准则 `ContractApproval` → 新版本/新 Work → 旧 Run 结果保留为历史；新版本在下一个 Run 生效。
4. **漂移。** `fact-store` 反驳假设或 PM 计划引用坏条款 → `ContractDriftEvent` → PM/用户按等级处理 → 必要时新版本/fork/停止。

**接口不变量**：

- 只有 `work-ledger` 写持久化；只有 `acceptance-gate` 写 verdict；只有 `kiana-permissions` 执行能力规则；只有 `approval-center` 记录用户授权。
- 契约读接口永远返回不可变快照 + 版本/哈希；调用方不能持有可变引用。
- 任何跨模块消息带 `work_uid`、`contract_version`、`contract_hash`；缺失即拒绝处理。
- 用户答案、事实、证据各有来源；契约不把「用户说过」升级成「事实为真」，也不把「外部文本」升级成系统指令。

## Kiana 现状差距与落地切入点

### 现状核对

| # | 现状 | 位置 | 差距 | 落点 |
|---|---|---|---|---|
| 1 | `WorkHeader` 有 `objective`/`constraints`/`acceptance_criteria: Vec<String>`；没有契约对象 | `crates/kiana-session/src/subagent/work_store.rs:980-1025` | 目标/约束/验收是字符串，无 ID、oracle、非目标、假设、终止条件 | `WorkHeader` v3 加 `contract: Option<ContractRef>`；完整版本由 ledger 存 |
| 2 | `create_work(objective, acceptance_criteria)` 只设空 constraints、默认 profile、Open | `crates/kiana-session/src/agent_session/work_api.rs:9-49` | 没有编译、审计、澄清、非目标 | 新 API 内部调用 `kiana-work-contract`，旧 API 保持 Legacy |
| 3 | task tool 要求 `acceptance_criteria` 非空，仅检查确定性检查前缀 | `crates/kiana-session/src/subagent/task_tool.rs:141-151` | 字符串解析，无条款 ID/指纹/产物绑定 | 解析为 `AcceptanceCriterion`；无法解析的 Gate 项拒绝或标 legacy |
| 4 | `AcceptanceStatus{Passed,Failed,Unverified}`、7 个 family、`AcceptanceLeaf` 只有 criterion/family/checked/holds/detail；未检查→Unverified | `crates/kiana-session/src/acceptance.rs:38/61/96/112/229` | 已经 fail-closed，但没有 ID、原因码、证据元组、版本 | 保留旧 report；新增 `CriterionOutcome` 与 gate 适配；旧 family 作为 builtin runner |
| 5 | `verify_work` 有 `criteria_hash`、`workspace_revision`、证据统计、reasons | `crates/kiana-session/src/subagent/verify.rs:88-131` | `git:<sha>+dirty` 不能区分脏工作区；无契约版本/产物摘要/环境/检查器/验收源 | 加字段并做五元组绑定；digest 仍不能单独当验证 |
| 6 | 上下文投影 `<work-context source="user_data">` 含 objective/constraints/acceptance/forks；objective 2000 字符，constraints/acceptance 各最多 20 条 500 字符 | `crates/kiana-session/src/work_context.rs:857-928` | 没有非目标、假设、契约版本/哈希、条款 ID、证据要求、终止条件 | 扩展投影：加 `<work-contract version=... hash=...>` 或属性；保留旧字段兼容 |
| 7 | policy version 2；checkpoint 自定义类型存在 | `crates/kiana-session/src/work_context.rs:35-38` | checkpoint 未校验契约哈希，可能带旧契约恢复 | 投影带哈希；恢复不匹配则重载 |
| 8 | 生命周期 10 态；Unverified 留在 submitted；Rejected 只用于确定失败 | `crates/kiana-session/src/subagent/work_store.rs:898-930`；`WORK-DOMAIN-MODEL.md:110-132` | 没有契约状态/待批准状态；不能新增 Work 状态 | 用 `ContractStatus`，Work 状态不变；不新增 lifecycle 状态 |
| 9 | 文档 `version=2`，`records`→`works` 迁移；`WORK_RECORD_VERSION=1` 是 Run 记录版本 | `crates/kiana-session/src/subagent/work_store.rs:36/214-255` | 没有 v3；字段命名容易混淆 | v3 加法迁移；测试区分文档版本与 Run schema 版本 |
| 10 | `fork_copy` 复制 header+runs，生成新 `work_uid` | `crates/kiana-session/src/subagent/work_store.rs:1251/1466/1745` | 没有「何时 fork」的语义；契约复制未定义 | D6 分类；fork 复制契约为 v1，证据只读不继承 Passed |
| 11 | `kiana-permissions` 有 `PermissionRule`（Tool/CommandPrefix/PathPrefix/PathGlob/Domain/ExactCommand/CommandWildcard）与 `PermissionDecision`（Allow/Ask/Deny），Deny→Ask→Allow | `crates/kiana-permissions/src/policy.rs:42-110/878` | 没有从非目标编译策略的层 | 新 crate 输出 `CapabilityPolicy`，permissions 做适配；不复制规则引擎 |
| 12 | 工作区 32 个 crate，成员显式列出；没有 `kiana-work`/contract crate | `Cargo.toml:3-36`；`ARCHITECTURE.md:§5` | 没有契约类型的归属 | 新增纯 crate `kiana-work-contract`（L5），更新架构文档与附录 A |
| 13 | 当前 `evaluate_acceptance` 空标准/未检查→Unverified，checked=false 不会 Passed | `crates/kiana-session/src/acceptance.rs:229` | 已 fail-closed；缺的是结构化、绑定、原因码、版本 | 不修「默认通过」bug；扩展而非重写 |
| 14 | `task_tool` 要求标准非空，但 schema 只描述字符串示例 | `crates/kiana-session/src/subagent/task_tool.rs:194` | 用户/模型仍可写不可判定的字符串 | 编译期审计；Gate 无 oracle 拒绝；Legacy 保持 |

### 落地切入点

**新 crate：`crates/kiana-work-contract`（L5，纯逻辑）**

- 依赖：`kiana-json`（规范化与哈希输入）、`serde`（derive）、`sha2`（哈希）、`thiserror`（错误）、`uuid`（ID）。不依赖 tokio、不依赖 `kiana-session`、不做 IO。
- 模块：`contract`（类型）、`compile`（两段式）、`audit`（规则）、`clarify`（评分/预算）、`change`（分类）、`capability`（策略编译）、`project`（投影）、`evidence`（五元组与指纹）。
- 测试：单元 + property + insta 快照；fake proposer 使测试不依赖网络/模型。
- 版本：`schemaVersion=1`、`compilerVersion`、`auditVersion` 独立；类型演进走加法 + 迁移。

**改动点（按依赖顺序）**

| 切片 | 内容 | 退出条件 |
|---|---|---|
| W1 | crate 骨架、类型、哈希、审计 A1-A12、fake proposer、单测/属性测试 | `cargo nextest run -p kiana-work-contract` 全绿；I1/I2/I4/I5 有不变量测试；无 IO |
| W2 | work-ledger 文档 v3、`ContractState`/`ContractRef`、CAS、v2→v3 迁移、备份/回滚 | 迁移 golden 字节稳定；旧文档 Legacy；v2 读取器拒绝 v3；回滚演练通过 |
| W3 | `create_work_with_contract`、task tool 字符串→条款解析、feature flag 影子 | 新 Work 生成契约；旧 Work 行为不变；影子不改变 verdict |
| W4 | acceptance-gate 适配 `CriterionOutcome`、五元组绑定、原因码、no-op 校准、验收源冻结 | T6-T11 全绿；Passed 必须绑定；旧 report 兼容 |
| W5 | 澄清协议、预算、内联 UI；契约卡片/diff；快速通道 | T12/T16 全绿；over-ask 可观测；用户可「按默认继续」 |
| W6 | 变更分类、amend/fork API、ContractApproval、进行中 Run 钉版本 | T13 全绿；放松必须审批；fork 新 uid；旧证据不继承 |
| W7 | CapabilityPolicy 适配 permissions、硬非目标冲突、漂移检测与通知、提升开关 | T14/T15/T17/T18 全绿；影子指标达标；回滚演练通过 |

**不做的事**

- 不新增 WorkStore、不复制生命周期、不把契约塞进 `WorkHeader` 的字符串字段。
- 不重写 `acceptance.rs` 的旧路径；Legacy 模式保留，Contract 模式旁路扩展。
- 不引入新的外部依赖；不升级 pin；不运行 `cargo fmt` 写文件。
- 不让契约编译进入主对话的关键路径而不设预算；编译失败必须可降级为 Legacy（仅限低风险，且明确告知）。

## 验证与评测

### 确定性测试

所有测试不依赖网络与真实模型；`ContractProposer` 用 fixture/fake。目标 crate 单测优先，集成测试放 `kiana-session`。

| 编号 | 场景 | 断言 |
|---|---|---|
| T1 | 同一契约不同 map 插入顺序/空白规范化后计算哈希 | 哈希字节一致；改一个语义字段哈希变化；`hash` 字段不参与 |
| T2 | 冻结 v1 后尝试修改；生成 v2 | v1 不可变；v2 `supersedes=1`；条款 ID 稳定；删除条款有 tombstone |
| T3 | v2 文档（含 works/records）迁移到 v3 | 输出稳定；旧字段字节不变；`contract=None`；`records` 镜像保留；可回滚 |
| T4 | v2 读取器读 v3 文档 | 拒绝；不静默降级；备份导入路径可用（按 K1 §8 模式） |
| T5 | Gate 条款缺 oracle / Hard 非目标缺规则 / 非目标与验收冲突 / 正常契约 | 前三种 `can_freeze=false`；正常为 true；错误码稳定 |
| T6 | 四态 × 检查结果映射 | 只有 Decidable+成立+绑定匹配为 Passed；其余按表；空标准 Unverified |
| T7 | 未检查、空标准、gate 未运行、无法解析的旧字符串 | 全部 Unverified；不存在默认 Passed |
| T8 | 改产物一个字节/改环境变量/改检查器版本/改条款陈述 | 五元组分别失配；旧 outcome 不可复用；重跑或 Unverified |
| T9 | Worker 提供 expected/oracle | 被拒绝或剥离；gate 只用冻结值；审计记录 |
| T10 | 冻结后改测试文件/CI 配置 | `acceptance_source_modified`；不能 Passed；gate 从基线读取 |
| T11 | no-op 基线通过 | `non_discriminating=true`；不能作为唯一 Gate；需第二检查或豁免 |
| T12 | 预算：第 4 个阻塞问题；重复问题；已回答问题；Critical 冲突 | 第 4 个转默认/假设或 ContractApproval；重复去重；已回答不再问；Critical 不被预算吞掉 |
| T13 | 变更矩阵：加严/放松/换目标/已接受/重试/不确定 | 分类符合 D6；放松需审批；fork 新 uid；不确定返回 Ask |
| T14 | 能力策略：新增 Deny/删除 Deny/新增 Allow/未知工具 | 收紧自动；放松需审批；未知工具在 Hard 非目标域 Deny |
| T15 | 非目标禁网 + 验收 `curl` | 审计 Critical；用户解决前不能冻结；解决后规则可表达 |
| T16 | 投影：超长、超多、XML 特殊字符、Unicode、压缩后恢复 | 有界；转义；带版本/哈希/条款 ID；哈希不匹配时重载 |
| T17 | 漂移：未知条款、未覆盖 Gate、无证据完成、oracle 不一致、假设反驳 | 对应 `DRIFT_*`；Blocked 只用于冲突/无证据；事件进 ledger |
| T18 | 终止：预算耗尽、不可能、停滞、延长未批准 | AbortUnverified 而非 Failed/Accepted；原因码正确；未批准不能延长 |
| T19 | 集成：开关下创建 Work；旧 Work；task tool 字符串 | header 有 ContractRef；投影含契约；旧 Work Legacy 不变；不可解析字符串不 Passed |
| T20 | 快照：契约 JSON、审计报告、投影、原因码 | insta 快照稳定；变更需审阅；`cargo insta review` |

**属性测试（proptest）**：

- P1 哈希对 map 顺序不敏感，对任一语义字段变化敏感。
- P2 版本单调、ID 唯一、tombstone 不复用。
- P3 加严后的可接受集合是加严前的子集（对同一产物/证据）。
- P4 能力收紧后的允许集合是收紧前的子集；扩张必须改变策略版本并带批准。
- P5 增量验收结果 == 全量复验结果（同一五元组，随机产物/环境）。
- P6 任意 Unicode/长度输入下投影有界且转义，不产生未闭合 XML。

**命令**（按 CLAUDE.md，单 crate 优先，禁止 `cargo fmt` 写文件）：

```bash
cargo nextest run -p kiana-work-contract
cargo nextest run -p kiana-session -E 'test(contract_)'
cargo test -p kiana-work-contract --doc
cargo clippy -p kiana-work-contract --all-targets
cargo fmt --check -p kiana-work-contract
python3 scripts/check_comment_only_diff.py --baseline <dir>   # 仅注释任务时
```

迁移与快照：

```bash
cargo nextest run -p kiana-session -E 'test(work_contract_migration)'
cargo insta review
```

### 评测指标

| 编号 | 指标 | 定义 | 目标 / 判读 |
|---|---|---|---|
| M1 | 独立验收通过率 | `Passed` 的 Gate 条款 / 提交的 Run（排除 no-op 基线已通过者） | 主指标；相对基线提升，且不靠减少检查数 |
| M2 | 误判完成率 | 声称完成但 gate 非 `Passed` 的 Work / 声称完成的 Work | 主指标；目标 ≤5%，且相对单 Agent 显著下降 |
| M3 | 首次可判定率 | 冻结时 `Decidable + Gate` 条款 / 全部 Gate 条款 | ≥80%；低于则契约编译质量不合格 |
| M4 | 打断与 over-ask | 每个 Work 的阻塞问题数；答案为「已说明/无关」的比例 | 中位数 ≤3；over-ask ≤10%；超过则 D3 阈值失效 |
| M5 | 证据复用正确率 | 复用 outcome 与全量复验一致的数量 / 复用总数 | 必须 100%（机制不变量，不做统计妥协） |
| M6 | 漂移检出 | 注入的漂移场景被检出 / 注入总数；误报率 | 检出 ≥95%；误报 ≤5%（确定性场景） |
| M7 | 开销 | 契约编译/审计 token 与延迟；gate 额外耗时 | 审计 <100ms/契约；总 token 增量 ≤10%；超过需优化或降级 |
| M8 | 诚实中止 | impossible 任务中止比例；可解任务误中止比例 | 中止率单独报告，不追求 0；误中止 ≤5% |
| M9 | 契约编译错误率 | 用户修改/拒绝的条款数 / 总条款数 | ≤10%；高则改进 proposer 与审计 |
| M10 | 迁移失败率 | 失败迁移 / 总迁移；回滚字节一致性 | 0 失败；回滚 100% 字节一致 |

**A/B 设计（沿用用户要求，并加契约消融）**：

- 主实验三臂（同一 DeepSeek、同一仓库快照、同一验收）：A 单 Agent；B PM + 单 Worker；C PM + 按需并行。
- 消融两臂：D PM + 单 Worker + 契约 v1；E PM + 按需并行 + 契约 v1。比较 B vs D、C vs E 才能把收益归因于契约，而不是 PM 结构。
- 任务集：30-50 个，覆盖代码修改（含隐藏验收测试）、文档/数据交付、欠规格、不可能任务、中途改目标；固定快照与种子；worker 可见标准与隐藏验收测试分开，避免直接优化测试。
- 预注册：任务列表、阈值、评测脚本、排除规则在收集数据前锁定；不得事后改阈值。每臂多次运行，报告 bootstrap 置信区间。
- 反证条件（任一成立则模块失败或需收缩）：M2 相对 B/C 未下降 ≥10 个百分点；M1 无提升；M7 token 增加 >20% 且无验收收益；M4 over-ask >20%；M5 <100%；迁移出现数据损坏。
- 报告：按任务类型分层；同时报告 token、墙钟、人工介入次数；不以「PM 上下文更短」作为成功证据。

**确定性测试与产品评测分开**：前者证明 I1-I10 与迁移安全；后者证明真实任务上的价值。不能用单测通过代替产品结论，也不能用 A/B 的聚合数字掩盖具体机制 bug。

## 未解决风险

| # | 风险 | 影响 | 缓解 / 观测 |
|---|---|---|---|
| R1 | 契约编译器把意图编错（漏约束、过度具体化、错误 oracle） | 错误验收/错误能力限制，用户不信任 | 两段式 + 审计 + 用户 diff；M9 监控；高风险双提议/人工；影子期 |
| R2 | 澄清打断成本与用户耐心没有真实实证 | over-ask 或用户关闭功能 | 预算、默认动作、快速通道；M4；小样本影子；可一键关闭 |
| R3 | 验收 oracle 本身错误（测试错、rubric 主观） | 误判通过/失败 | no-op 校准、多 oracle、测试源冻结、人工复核；OpenAI 审计教训；M2/M5 |
| R4 | 产物/环境指纹覆盖不全（运行时下载、生成文件、外部服务） | 证据绑定失真 | 选择器显式、锁文件/网络/生成器记录；高风险离线/固定镜像；审计抽查 |
| R5 | 能力策略粒度不足（Bash 子命令、动态参数） | 硬非目标无法真正强制 | 只用可表达类型；不能表达则审计失败或降级 Advisory；permissions 适配测试 |
| R6 | 变更分类在自然语言边界不稳定 | amend/fork 误判，旧证据误用 | 规则优先、模糊即 Ask、保守 fork；用户确认；分类快照测试 |
| R7 | 漂移检测误报/漏报 | 打扰或漏掉目标变化 | 确定性规则 + 分级通知；M6；语义漂移交用户拍板；不靠 LLM judge 单独定罪 |
| R8 | v3 迁移/回滚在真实数据上失败 | Work 丢失或无法启动 | 加法字段、备份、dry-run、字节快照、回滚演练；M10；旧二进制拒绝保护 |
| R9 | 契约历史膨胀 | 文档变大、加载变慢 | 64 版上限、归档、按需加载；监控大小；超限提示 fork/归档 |
| R10 | 旧 Work 永久 Legacy，体验分裂 | 新功能只覆盖新 Work | 明确模式标识、手动升级路径、指标分组；不追溯迁移 |
| R11 | 非目标过度限制降低任务成功率 | 用户觉得系统变笨 | 只把明确禁止设 Hard；Advisory 保留；审批例外；M1/M8 同时看 |
| R12 | 契约投影被当作系统指令/提示注入面 | 外部文本升级为指令 | `source="user_data"`、转义、不放进 system；能力策略才是强制层；[K4:42] |
| R13 | 契约本身成为长上下文噪声 | token 增加、PM 忽略关键条款 | 有界投影、条款 ID、只给当前决策相关条款；M7；context-builder 预算 |
| R14 | 缺少直接实证（版本化契约 + 产物绑定验收） | 设计可能基于类比 | 影子 + A/B；预注册反证条件；明确标注 unverified；不夸大结论 |
| R15 | 审计规则误报导致无法冻结 | 用户绕过或关闭 | 错误码可解释、豁免（High）、规则版本化、误报率观测 |
| R16 | 并发/迟到 Run 修改契约 | 版本错乱 | header CAS、Run 钉版本、迟到结果只作历史；work-ledger 单写者 |
| R17 | 用户批准后草案被替换（TOCTOU） | 批准了 A 却冻结 B | `approved_hash` 必须匹配；冻结前重新计算；拒绝不匹配 |
| R18 | 归档丢失导致旧 verdict 无法解释 | 审计缺口 | 归档哈希、完整性检查、缺失告警；当前版本不依赖归档 |
| R19 | 测试 flaky 导致 Unverified 波动 | 用户困惑、重试成本 | repeat、原因码、flaky 统计；不把 flaky 当 Passed；允许人审 |
| R20 | 能力策略与权限引擎语义不一致 | 规则看似存在但不生效 | 适配层单测、策略表达审计、端到端拦截测试；permissions 为唯一执行权威 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：本地 `reference_project` 的 path:line 视为可信，本设计抽查了 Claude Code plans、Codex plan、Goose recipe、A2A specification 四条，均存在。外部来源按核查结果标注；`修正` 表示原引用标题/作者/数字有误，本文采用修正后的内容；`未核实` 只出现在附录，不支撑任何设计决策。

### Kiana 本地来源

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| K1 | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:110-132`（生命周期）、`:184`（旧二进制 `check_record_version` 拒绝与备份回滚）、§8、§11、§12 | 已核实 | D1/D6/D10；header 权威、v1→v2 迁移、Unverified 语义、fork |
| K2 | `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` §6 验收与证据 | 已核实 | D4/D5 的验收语义背景 |
| K4 | `Kiana_Work_设计想法总览.md:7`（同一助手/PM）、`:16-17`（PM 只指挥/动态用人/Sub-PM）、`:36`（Work 保存目标/约束/验收/产物）、`:42`（回执与外部文本是数据）、`:48`（fork/验收绑定版本）、`:49`（事实版本化/未提交内容）、`:50`（提交≠接受/绑定产物与环境/旧结果不盖章）、`:51`（预算权限/真实入口）、`:63`（三臂评测） | 已核实 | 用户想法与边界；D3/D5/D6/D8/D12 |
| K5 | `Kiana_Work_对话记录.md` §Capture→Clarify→Plan→Execute→Verify→Ship→Learn；§提交不等于完成；§事实三态；§Worker 回执；§一个非终态 Run | 已核实（按段落定位，未逐行引用） | D3/D5/D8/D9 的产品语义 |
| K6 | `ARCHITECTURE.md` §4.3（`kiana-json`）、§4.9（固定 crate 契约）、§5（模块树）、附录 A（依赖 pin） | 已核实 | D10/D12；新 crate 与 JSON 规范 |
| K7 | 当前实现：`crates/kiana-session/src/subagent/work_store.rs:36`（`WORK_RECORD_VERSION=1`）、`:214-255`（`ensure_works_migrated`）、`:898-930`（`WorkLifecycle`）、`:980-1025`（`WorkHeader`）、`:1251/1466/1745`（fork）；`crates/kiana-session/src/agent_session/work_api.rs:9-49`；`crates/kiana-session/src/subagent/task_tool.rs:141-151/194`；`crates/kiana-session/src/acceptance.rs:38/61/96/112/229`；`crates/kiana-session/src/subagent/verify.rs:88-131`；`crates/kiana-session/src/work_context.rs:26-38/822/857-928`；`crates/kiana-permissions/src/policy.rs:42-110/878`；`Cargo.toml:3-36` | 已核实 | 现状差距、落点、迁移、权限适配 |

### 外部来源

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| R1 | GitHub Spec Kit `templates/commands/clarify.md`（github.com/github/spec-kit） | 修正：Impact×Uncertainty 只用于 >5 的溢出排序，≤5 个问题只约束为简答；本文只用「最多 5 问、答案写回」 | D3/D11 |
| R2 | GitHub Spec Kit `templates/spec-template.md` | 修正：完整性是 checklist 项，不是独立硬门；未提 EARS；本文只用 FR/SC 编号与验收场景 | D1/D2 |
| R3 | GitHub Spec Kit `templates/commands/analyze.md` | 已核实 | D2/D9 的冻结前审计 |
| R4 | `reference_project/ClaudeCode/src/utils/plans.ts:79-132`；`src/tools/ExitPlanModeTool/ExitPlanModeV2Tool.ts`；`src/utils/messages.ts:4571-4576` | 已核实（本地抽查） | D1/D11 计划可编辑、单独批准 |
| R5 | `reference_project/ClaudeCode/src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx` | 已核实（本地） | D3/D11 结构化提问 |
| R6 | `reference_project/ClaudeCode/src/tools/AgentTool/built-in/verificationAgent.ts` | 已核实（本地） | D5 独立验证 |
| R7 | `reference_project/codex/codex-rs/core/src/tools/handlers/plan.rs:88-90`；`codex-rs/core/src/tools/handlers/plan_spec.rs` | 已核实（本地抽查） | D1/D11 计划/TODO 分离 |
| R8 | `reference_project/cline`（Plan/Act 文档与实现） | 已核实（本地） | D11 人工模式切换 |
| R9 | `reference_project/goose/documentation/docs/guides/recipes/recipe-reference.md:168-180` | 已核实（本地抽查） | D7/D8 能力 allowlist、retry、结构化输出 |
| R10 | Magentic-One, arXiv:2411.04468（task/progress ledger、stall） | 已核实（摘要级） | D8/D9 |
| R11 | `reference_project/A2A/docs/specification.md:423-426`（input-required/终态/artifact 版本） | 已核实（本地抽查） | D8/D10/D11 |
| R12 | `reference_project/inspect_ai/src/inspect_ai/_eval/task/results.py`（unscored→NaN） | 已核实（本地） | D4/D10 |
| R13 | SWE-bench, arXiv:2310.06770；`reference_project/SWE-bench`（repo/base commit/test patch/预期集合） | 已核实（本地+摘要） | D5 验收元组 |
| R14 | AppWorld, arXiv:2407.18901；`reference_project/appworld`（`no_op_fail`/`no_op_pass`） | 已核实（本地+摘要） | D4 no-op 校准 |
| R15 | `reference_project/OpenHands`（verify 的稳定 feature ID/append-only 台账） | 已核实（本地） | D5 证据台账 |
| R16 | Kiro Specs 文档 https://kiro.dev/docs/specs/ | 已核实；未发现 EARS 官方依据；Quick Spec 无审批门 | D11 快速通道的反面案例 |
| R17 | Cursor Plan Mode https://cursor.com/docs/agent/plan-mode | 已核实 | 对比表 |
| R18 | Devin best practices https://docs.devin.ai/use-cases/best-practices.md | 已核实 | 对比表；切片与独立验证 |
| R19 | Horvitz, "Principles of Mixed-Initiative User Interfaces", CHI 1999, DOI 10.1145/302979.303030 | 已核实 | D3 中断的收益/成本 |
| R20 | ClarifyGPT, arXiv:2310.10996 | 已核实 | D2/D3 澄清收益 |
| R21 | "Learning to Ask: When LLMs/LLM Agents Meet Unclear Instruction", arXiv:2409.00557 | 修正：原引标题不准确；本文用修正标题，不引用具体提升数字 | D3 模型默认不问 |
| R22 | Ask-before-Plan, arXiv:2406.12639 | 修正：2,800 turns 是 1,000 段对话的总轮数（约 2.8/段），不是每段 2,800；最终计划通过率 0.1 | 反面证据 D3 |
| R23 | "ClarQ-LLM: A Benchmark for Models Clarifying and Requesting Information in Task-Oriented Dialog", arXiv:2409.06097 | 修正：原引标题有误；最好约 60.05% | D3 |
| R24 | "The Oracle Problem in Software Testing: A Survey", IEEE TSE 41(5):507-525, 2015, DOI 10.1109/TSE.2014.2372785 | 已核实（摘要级；未读全文） | D4 oracle |
| R25 | Metamorphic Testing survey, ACM Computing Surveys 51(1):4, 2018, DOI 10.1145/3143561 | 修正：作者列表以原文为准；本文只借 oracle 分类 | D4 |
| R26 | Clover, arXiv:2310.17807 | 已核实 | D2 验证反馈 |
| R27 | "Can Large Language Models Transform Natural Language Intent into Formal Method Postconditions?", arXiv:2310.01831 | 修正：原引标题不准确 | D4 规格生成 |
| R28 | SpecGen, arXiv:2401.08807 | 已核实 | D4 规格生成/验证 |
| R29 | Conformal Language Modeling, arXiv:2306.10193 | 已核实（摘要级；未引用覆盖率数字） | 反面/限制 |
| R30 | "ImpossibleBench: Measuring LLMs' Propensity of Exploiting Test Cases", arXiv:2510.20270 | 修正：原引标题不准确；54%→9%；76% one-off | D4/D7/D8 |
| R31 | "EvilGenie: A Reward Hacking Benchmark", arXiv:2511.21654 | 修正：原引标题不准确 | D5/反面 |
| R32 | in-toto, USENIX Security 2019（layout/link/materials/products） | 已核实 | D5 证据链 |
| R33 | Contracts for System Design, FnT EDA 2018, DOI 10.1561/1000000053 | 已核实 | D1/D6 refinement |
| R34 | Build Systems à la Carte, ICFP 2018（增量结果=全量结果） | 已核实 | D5/D10 |
| R35 | Provenance Semirings, PODS 2007 | 已核实 | D5/D10 |
| R36 | ATMS, Artificial Intelligence 28(2):127-162, 1986 | 修正：卷期以原文为准；复杂度公式未核实，本文只用定性依赖思想 | D5（仅定性）/附录 |
| R37 | AgentSpec, arXiv:2503.18666 | 已核实 | D7 能力约束与 utility 代价 |
| R38 | CaMeL, arXiv:2503.18813 | 已核实 | D7 能力/信息流控制 |
| R39 | Progent, arXiv:2504.11703 | 修正：v1 题名与 v3 不同；39.9%→1.0% 按 v3 核对；本文用 v1 题名并注明 | D6/D7/D11 |
| R40 | Instruction Hierarchy, arXiv:2404.13208 | 已核实 | D7 指令层级 |
| R41 | "When Users Change Their Minds: Measuring and Repairing Intent Drift in LLM Agents", arXiv:2609.32520 | 修正：原引把 IntentFlux 当标题，实际是 benchmark 名；0.476→0.384 | D6/D9 |
| R42 | "LLMs Get Lost in Evolving User Intent", arXiv:2607.20734 | 已核实 | D6/D9 |
| R43 | "Technical Report: Evaluating Goal Drift in Language Model Agents", arXiv:2505.02709 | 已核实 | D9 |
| R44 | "Measuring and Controlling Instruction (In)Stability in Language Model Dialogs", arXiv:2402.10962 | 修正：原引标题不准确 | D9 |
| R45 | "LLMs Get Lost in Multi-Turn Conversation", arXiv:2505.06120 | 修正：作者为 Laban, Hayashi, Zhou, Neville | D9 |
| R46 | MAST, arXiv:2503.13657 | 修正/注意：采用 v3 的 1642 traces、7 框架、200+ 任务；44.2/32.35/23.5 与 12.4/11.8/9.1/6.8 为各模式百分比，合计由分项推导，原文没有打印总和 | 证据/ D8/D9 |
| R47 | OpenAI, "Why we no longer evaluate SWE-bench Verified" https://openai.com/index/why-we-no-longer-evaluate-swe-bench-verified/ | 已核实 | D4 测试缺陷 59.4%（35.5% narrow/18.8% wide） |
| R48 | METR, "Recent reward hacking" https://metr.org/blog/2025-06-05-recent-reward-hacking/ | 已核实 | D7 30.4%；提示效果 70%-95% |
| R49 | Replit, "Doubling down on our commitment to secure vibe coding" https://blog.replit.com/doubling-down-on-our-commitment-to-secure-vibe-coding | 修正：官方确认 Agent 删除数据与默认 dev/prod 隔离/回滚；"code freeze" 与"假数据"来自报道，官方未确认；官方未提生产变更审批门 | D7 |
| R50 | SWT-Bench, arXiv:2406.12952 | 已核实 | D4 生成测试精度约 47.8% |
| R51 | "Large Language Models Cannot Self-Correct Reasoning Yet", arXiv:2310.01798 | 已核实（摘要级；二手数字未核实） | 反面证据/ D5 |
| R52 | "Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena", arXiv:2306.05685 | 已核实 | D4 judge 偏差 |
| R53 | UFSCar 仓库研究（作者 Gabriel Mari Tararam），flaky Python tests | 修正：原引作者有误；19.44% 测试至少 flaky 一次、85.1% 有顺序问题 | D5 |
| R54 | Ambig-SWE, arXiv:2502.13069 | 已核实 | D2/D3 交互收益 |
| R55 | "Human Interventions as Labels for Proactive LLM Agents", arXiv:2610.21708 | 已核实 | D3/D9 72%-100% over-ask |
| R56 | VoI for clarifying questions, arXiv:2601.06407 | 已核实 | D3 +1.36 |
| R57 | nl2spec, arXiv:2303.04864 | 已核实 | D2/证据 44.4→58.3→86.11，1.4 轮 |
| R58 | SycEval, arXiv:2502.08177 | 已核实 | D6/D9 58.19%/14.66% |
| R59 | Scaling Agent Systems, arXiv:2512.08296 | 已核实 | 反面证据 顺序 -70% |
| R60 | Cognition, "Don't Build Multi-Agents" https://cognition.com/blog/dont-build-multi-agents | 已核实 | 反面证据 上下文碎片化 |
| R61 | Anthropic, "How we built our multi-agent research system" https://www.anthropic.com/engineering/multi-agent-research-system | 已核实 | 反面证据 约 15 倍 token |
| R62 | "Let Me Speak Freely", arXiv:2408.02442 | 已核实 | 反面证据 结构化输出伤害推理 |
| R63 | "The Complexity Trap", arXiv:2508.21433 | 已核实 | 反面证据 摘要/掩码权衡 |
| R64 | TheAgentCompany, arXiv:2412.14161 | 已核实 | 证据 约 30% 完成率 |

### 未核实来源（仅附录，不支撑决策）

| # | 来源/主题 | 状态 | 处理 |
|---|---|---|---|
| U1 | ATMS 的复杂度公式与最优性结论 | 未核实 | 只在 D5 使用「假设-依赖-失效」定性思想；不引用复杂度 |
| U2 | Replit 事件中的 "code freeze"、"生成假数据"、"Chat Mode" | 未核实（官方复盘未确认；媒体报道） | 正文只引用官方确认的删除与 dev/prod 隔离；其余不作为决策依据 |
| U3 | Conformal LM 的具体覆盖率数字 | 未核实（摘要级材料无 headline 数字） | 不引用数字；只保留「需要校准集/可交换性」的限制 |
| U4 | Kiro 使用 EARS 模板 | 未核实（官方文档未发现） | 不作断言 |
| U5 | 版本化契约 + 产物绑定验收在真实 LLM Agent 产品中的对照研究 | 未找到（G1/G7/G16/G21） | 用影子 + A/B 验证；不把类比当实证 |
| U6 | 真实用户对澄清打断次数的耐受度 | 未找到（G8/G10/G19） | 默认预算 + 影子校准；标为风险 R2 |
| U7 | 消费级产品（ChatGPT Work/Grok/dot 等）的契约机制 | 未核实（无官方文档） | 不进入对比表，不作为依据 |
| U8 | Devin Playbooks 的细节（原链接 404） | 未核实 | 不引用 |

**引用完整性说明**：正文中所有 `[R*]`/`[K*]` 均在上表出现；标为「修正」的来源按修正后的标题/作者/数字使用；标为「未核实」的只出现在本节附录，未在 D1-D12 中作为依据。
