# 12 上下文编译器（Context Compiler）

> 状态：设计稿（2026-11-27）。本文描述目标形态与落地路径，不表示当前分支已经实现。现状判断基于 [1][2][3][4][5] 与本地 `reference_project` 源码抽查；外部引用按文末状态使用。

上下文编译器不是“把历史消息拼起来”的辅助函数，而是 Kiana 中唯一决定“模型这次能看到什么”的部件。它把 Work 账本、会话投影、焦点、角色、事实版本、预算与策略编译成一次不可变的 Provider 请求，并产出可复算的 revision 与 attestation。默认路径必须是确定性的；模型只能在被限定的压缩环节里填充字段，不能决定作用域、信任级别或事实权威。

## 职责与边界

| 项目 | 内容 |
|---|---|
| 负责 | 唯一强制编译路径；Work 作用域投影与压缩后重投影；按角色组装 section；token 预算与裁剪（保留 tool 对）；压缩策略与触发点；信任级别标注；revision 与每请求 attestation；证据句柄与按需展开协议；编译报告 |
| 不负责 | 判定事实是否为真（fact-version-graph）；决定下一步做什么（pm-orchestrator）；检索候选（memory-rag）；执行工具（runtime）；验收判定（verification）；Provider wire 编码与重试（adapter） |
| 输入 | 会话投影、Work 快照与生命周期、焦点状态、请求用途与角色、事实 revision 集合、Worker 回执、memory 候选、hook 上下文、预算与策略 |
| 输出 | `CompiledRequest { context, revision, attestation, report }`；失败时 typed error，零 Provider 请求 |
| 成功判据 | 同一输入、同一策略、同一 `kiana-json` 序列化下，两次编译字节相同；任何失败都不发送“看起来正常”的全量请求 |

三条不可协商的边界：

1. **编译器不判定事实为真。** 它只读取事实图的 revision、有效期和证据句柄；事实是否仍然成立由 fact-version-graph 决定。编译器可以在 revision 中记录“这条决策依赖哪个事实版本”，但不能把模型的推测升级为事实。
2. **编译器不替 PM 决策。** 它保证 PM 看到的是当前决策需要且仍然有效的视图，不决定“下一步派谁、做什么”。压缩摘要里的 `next_actions` 只是建议，不是调度指令。
3. **编译器不执行工具。** 证据展开是受控读取，有次数与大小上限；它不是 Bash、不是文件写入、不是 Worker 接管。

与“Context Manager Agent”的区别：消息顺序、角色、预算、来源标记、tool 对配对、作用域与失败语义由确定性代码掌握；模型最多在被限定的 scoped 输入上填充 checkpoint 字段。这样同一份输入可以字节复现，作用域泄漏可以被测试直接证伪。

继承 V1.1 的 I1–I12 [1]，本设计新增以下编译器内部不变量：

| ID | 不变量 | 失败语义 |
|---|---|---|
| C13 | 同一输入与策略产生字节相同的请求；摘要/时间戳/随机 id 不得进入稳定前缀 | 测试失败即阻止发布 |
| C14 | checkpoint 按 Work revision、事实 revision、policy_version、covered ids、producer 失效 | 不匹配即重建，不静默复用 |
| C15 | 角色投影：共享决策/约束/验收只读，执行历史与其它 Work 隔离 | 越界即 fail-closed |
| C16 | 被压缩内容必须有证据句柄；展开有界、可审计、继承信任 | 句柄失效标 unknown |
| C17 | 编译/压缩/展开可取消；Work 切换后晚到结果必须丢弃 | 不得写入新 Work |
| C18 | 缓存感知：稳定前缀、尾部裁剪、批式清理；缓存收益不得压过正确性 | 记录 miss 原因，不跨 Work 复用 |

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出或确认的

| 编号 | 内容 | 来源 | 本设计如何落实 |
|---|---|---|---|
| U1 | 通用 Agent 要支撑真实日常工作与多任务反复切换；只靠聊天上下文和记忆不够 | [6] §1；[7] 11-08：“光用上下文加记忆是不是不适合日常工作，尤其是多任务” | Work 级作用域 + 每请求编译，而不是一条不断增长的历史 |
| U2 | 用户体感仍是一条对话；内部按当前工作动态取相关信息、剔除不相关；RAG 和 branch 只是类比，不要求照搬 | [6] §1；[7] 11-08：“构建动态的上下文……把不相干的剔除掉” | 对话投影与请求视图分离；请求视图按 Work 重建 |
| U3 | Work Agent 只指挥和思考；信息由子 Agent 获取后反馈，或构建上下文时带入；必须时才看原文或代码；减少 Bash 原始输出进 PM，优先抽象描述与关键结果 | [7] 11-25 原话；[6] §3 | 角色分区 + WorkerReceipt + 证据句柄 + 按需展开 |
| U4 | PM 自己决定需要多少 Worker；复杂项目可给一级 Sub-PM | [7] 11-25：“它自己来决定需要多少员工……甚至可以给出 sub pm 的权限” | PM/Worker/Sub-PM 角色 profile；第一版只开放一层 Sub-PM |
| U5 | 大量时间和 token 花在确定事实上；希望借助版本控制或同类机制，让上下文构建拿到正确且实时的事实 | [7] 11-25 原话 | checkpoint 绑定 Work/事实 revision；事实图提供 revision；编译器只消费不判定 |
| U6 | 压缩/溢出后不能丢 Work 作用域；恢复附件要按 Work 过滤；提交不等于验收 | 历史 V1.1 评审裁决，见 [7] 评审往来与 [5] §11；这是历史规格，不是本轮用户新指令 | 继承 I3/I11；recovery 按 Work 过滤；验收证据独立 |
| U7 | 设计问题默认同时查支持证据与反例，不接受只列支持文献 | [6] §2 第 5 条（研究方法要求） | 本文研究证据分“支持/反面”，修正项单列 |

### 调研新增的工程机制（不是用户提出的）

| 编号 | 机制 | 来源 | 说明 |
|---|---|---|---|
| R1 | 用确定性 Context Compiler 而不是 LLM Context Manager 决定消息结构 | [7] 历史回复；[1] | “Context Compiler”一词来自历史回复，不是用户原话；用户采纳的是“动态构建上下文”的方向 |
| R2 | 观察掩码优先于 LLM 摘要 | [19] | 本轮调研新增；默认策略由此而来 |
| R3 | 结构化 checkpoint 字段 | [14][13][12] | 调研新增；用户只要求“事实正确且实时” |
| R4 | 有效窗口 = 窗口 − 摘要预留 − buffer；连续失败熔断 | [8] | 调研新增 |
| R5 | 消费者/角色分区的 section registry | [11] | 调研新增 |
| R6 | pointer + 归档 transcript，保留可回读证据 | [15] | 调研新增 |
| R7 | 批式清除与缓存前缀稳定 | [9][10][22][39] | 调研新增 |
| R8 | 信任标签、污点传播、支持集 | [26][27][28][29] | 调研新增 |
| R9 | 依赖失效：声明依赖、局部重算 | [33][34] | 调研新增 |
| R10 | provider-native 压缩作为不透明基线 | [40][12] | 调研新增 |
| R11 | 证据展开预算 | [15][20] | 调研新增 |
| R12 | 编译报告 + 压缩策略独立评测 | [18][5] | 调研新增 |

用户明确不照搬的东西：Temporal/Restate 式确定性重放、MemGPT 的双库+向量栈、树搜索规划；`reference_project/ClaudeCode` 是无许可的还原副本，只能看设计，不能移植代码 [7]。本设计只借机制，不复制实现。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code autoCompact [8] | 有效窗口扣除摘要预留；warning/error buffer；连续 3 次失败熔断；摘要上限 20,000，p99.99 为 17,387，buffer 13,000 | 有效窗口公式、熔断、按模型 profile 配置 | 全局会话级摘要，不区分 Work；参数是 Claude 模型经验值，不能直接照搬到其它模型 |
| Claude Code microCompact / apiMicrocompact [9][10] | 白名单工具结果清除；`[Old tool result content cleared]` 占位；`clear_at_least` 批量；`exclude_tools`；thinking 清理 | 确定性掩码、批式清理、pin/排除 | 工具白名单是 Claude 工具集；服务端策略不感知 Work/角色 |
| Codex compact [12] | replacement history；compaction user message 上限 20,000；summary prefix；pending input 插入 | 替换历史结构、上限、pending 保留 | 单条 assistant 摘要作为基线；无角色投影；不建模 Work |
| Codex guardian-context [11] | `SectionRegistry`；`ContextTarget` Sync/Async；`SectionScope` Shared/SyncOnly/AsyncOnly；必需证据缺失返回 Err，不返回部分上下文 | 角色/消费者分区、fail-closed、注册顺序 | 只服务 Guardian 审查；不承担主历史压缩与预算 |
| opencode compaction [13] | summary + `keepID` 原文尾部；近阈值后台摘要；summaryRoom/tail 限制 | 保留尾部、后台预计算、触发点 | 自由文本摘要；无 Work、无证据句柄、无版本失效 |
| goose structured summary [14] | `user_intent`、`errors_and_fixes`、`pending_tasks`、file activities；normalize；raw-text fallback | 类型字段、容错解析、回退 | 无版本失效；摘要仍由模型自写 |
| oh-my-pi FreshStart [15] | 任务消息 + pointer 指向磁盘 transcript + 保留尾部；归档全部丢弃轮次 | pointer/归档/可回读 | 依赖文件系统；无事实版本；无角色 profile |
| SWE-agent LastNObservations [16] | 只保留最近 n 条观察，旧观察替换为省略提示；polling；tag 例外 | 确定性省略、tag pin、原论文保留最近 5 条观察 | 无语义摘要；无 Work；省略后不可回读 |
| gemini-cli compression [17] | `compressHistory`；functionCall/functionResponse 邻接破坏时回退未压缩历史 | tool-pair 不变量 + 显式回退 | 回退全量；我们只允许回退 scoped skeleton |
| AG2 compaction verifier [18] | rollout 边界评分；策略报告；置换 p 值；失败不对称 | 压缩策略评测 harness | 研究工具，不在请求路径 |
| Anthropic context engineering [20] | compaction、结构化笔记、子 Agent 摘要（1,000–2,000 tokens）、JIT 检索 | 分层策略、JIT | 指南不是机制；子 Agent 摘要会丢证据 |
| Manus [22] | KV-cache 命中率；append-only；mask 不 remove；文件系统当上下文；保留错误 | 缓存感知、掩码、文件证据 | 产品特定；无 Work 隔离 |
| Cognition [23] | 不要多 Agent；共享完整上下文；动作携带隐式决策；单线程线性 | 共享决策/约束，避免部分上下文冲突 | 与用户 PM/Worker 方向冲突；用共享 section 缓解 |
| OpenAI /responses/compact [40] | 服务端压缩为不透明 item | provider-native 基线 + producer 元数据 | 不可审计、不可移植、不能作为唯一路径 |
| Kiana V1.1 [1][2][3] | scoped projection、checkpoint、revision、attestation、I1–I12 | 作为当前基线 | checkpoint 自由文本、无角色、digest 不完整 |

## 研究证据（支持 / 反面，分开列）

### 支持

**S1 旧工具观察是主要噪声，掩码是低成本基线。** The Complexity Trap 在其测试设置中报告：只做观察掩码即可匹配或超过 LLM 摘要的解决率，同时成本约为后者的一半；混合策略（先摘要再掩码）多出一次摘要轮次，且摘要读取的是未掩码历史，因此没有表现出相对掩码的增益 [19]。**含义：** L0 掩码应作为默认，L1/L2 必须单独证明收益。

**S2 长上下文不是免费的。** Context Rot 用 8 种输入长度 × 11 个 needle 位置测试多个模型，报告性能随输入长度增加而下降，且未发现显著位置效应；Lost in the Middle 报告相关信息位于中间时性能下降 [24][25]。**含义：** 不能把“窗口够大”当作不编译的理由；作用域与压缩是能力问题，不只是成本问题。

**S3 结构化摘要可以容错解析。** goose 的 `StructuredSummary` 把 `user_intent`、`errors_and_fixes`、`pending_tasks`、file activities 分开，解析时 normalize，并在 JSON 解析失败时保留 raw-text fallback [14]。**含义：** checkpoint 应采用 typed 字段 + 容错回退；一个字段坏了不能丢掉整份摘要。

**S4 指针/归档可以在缩小活动上下文的同时保留可回读证据。** oh-my-pi 的 FreshStart 把会话重建为“任务消息 + 指向磁盘 transcript 的 pointer + 保留的尾部”，所有被丢弃的轮次都进入归档 [15]。**含义：** 压缩不必销毁证据；证据句柄应指向归档而不是复制全文。

**S5 确定性省略与 tool-pair 不变量是成熟做法。** SWE-agent 的 LastNObservations 用“旧环境输出省略”替换旧观察，原论文保留最近 5 条；gemini-cli 在压缩破坏 functionCall/functionResponse 邻接时显式回退 [16][17]。**含义：** 裁剪必须以 tool 对为原子单位，并有显式回退路径。

**S6 生产级 section 作用域与 fail-closed 可行。** Codex guardian-context 用 `SectionScope` 按消费者过滤 contributor，必需证据缺失时返回 `SectionError` 而不是部分上下文 [11]。**含义：** 角色 profile 可以用同样的注册表实现，且失败必须是显式的。

**S7 有效窗口与失败熔断有生产先例。** Claude Code autoCompact 用 `context_window − summary reserve − buffer` 计算有效窗口，摘要上限 20,000，p99.99 为 17,387，buffer 13,000，并允许连续 3 次失败后停止自动压缩 [8]。**含义：** 触发阈值不能直接用原始窗口；必须有失败熔断，否则压缩会变成新的故障源。

**S8 append-only 与掩码对缓存更友好。** Manus 把 KV-cache 命中率列为核心指标，主张 append-only、mask 而不是 remove、把文件系统当外部上下文；Anthropic prompt caching 要求前缀完全一致才命中 [22][39]。**含义：** 编译布局应稳定前缀、尾部变化，批式清理，记录 cache 指标。

**S9 指令权威需要分层，而不是只靠转义。** Instruction Hierarchy 表明模型对 system/user/tool 的优先级有可训练偏好；CaMeL 用 planner/executor 分离与能力约束防注入；FIDES 用信息流控制与污点跟踪 [26][27][28]。**含义：** Work 字段与工具输出是数据，不能因为“来自受信代码”就升级为指令；摘要继承来源的信任级别。

**S10 证明与支持集可以落到请求边界。** in-toto 用链路元数据证明构建步骤；provenance semirings 用支持集记录输出来自哪些输入；端到端论证要求完整性在端点校验 [29][30][31]。**含义：** 每次请求记录 source ids、excluded ids 与 digest；attestation 在分发边界校验，而不是只在日志里记录。

**S11 依赖失效比全量重建更可行。** Bazel Skyframe 用声明依赖做局部失效与重算；Concord 的受控实验支持“文件改变后旧工具观察需要更新”，但未覆盖全部派生事实与旧决策 [33][34]。**含义：** checkpoint 失效应绑定 Work/事实 revision 与证据 hash，而不是每轮重建。

**S12 压缩策略需要独立评测。** AG2 compaction verifier 用同一批边界对比多种压缩策略、输出策略报告与置换 p 值；Kiana V1.1 已有 I1–I12 测试矩阵 [18][1]。**含义：** 压缩策略不能只靠个案判断，必须有确定性测试 + 对照实验。

### 反面

**C1 掩码不是对所有模型都更好。** 同一份 Complexity Trap 证据中，Gemini Flash（thinking 模式）上掩码相对原始上下文为 −4pp [19]。**应对：** 按模型 profile 开关 L0-a；默认保留原始尾部与 pin 集；用评测决定该模型是否启用掩码。

**C2 摘要会丢失败证据，且模型自纠不可靠。** 摘要倾向于保留“结论”而丢掉失败命令、反例与验收细节；LLM 在没有外部反馈时不能可靠纠正自身推理 [19][37]。**应对：** 最新失败、反例、验收证据进入 pin 集，永不摘要掉；checkpoint 保留 `unknowns`；摘要只做压缩，不做事实判定。

**C3 部分上下文会导致冲突决策。** Cognition 指出多 Agent 各自持有不完整上下文时，会做出互相矛盾的隐式决策；多 Agent 的收益依赖任务结构与协调开销，在编码/终端任务上并不稳定占优 [23][35]。**应对：** 决策、约束、验收标准作为 shared section 对所有角色只读；角色隔离只隔离执行历史与证据，不隔离共同决策。

**C4 只靠分隔符防不住注入。** Instruction Hierarchy、CaMeL、FIDES 都表明需要权威分层、能力限制或信息流控制，而不是把不可信文本包在标签里 [26][27][28]。**应对：** 不可信内容永不成为 system；工具结果保持 tool role；展开受控；工具过滤/沙箱属于 runtime 与 permission，不由编译器单独承担。

**C5 provider-native 压缩不透明且不可移植。** 服务端压缩块通常不可读、绑定 provider/模型，换模型或换 provider 后不能复用 [40]。**应对：** L3 只作为可选基线，记录 producer/model/prompt hash；跨 provider 失效；不能成为唯一路径。

**C6 缓存失效的成本可能超过裁剪收益。** 前缀一变，缓存写入成本可能高于省下的 token；不同 provider 的缓存计价不同 [22][39]。**应对：** 稳定前缀 + 尾部裁剪 + 批式清理；记录 cache_eligible/cache_hit；Work 切换允许 miss；不以缓存为由跨 Work 复用内容。

**C7 长上下文基准多为合成检索，外部效度有限。** Context Rot 与 Lost in the Middle 主要测检索/问答，不等于编码 Agent 的真实工作负载 [24][25]。**应对：** 评测必须用真实任务与独立验收，不能只用 needle 基准。

**C8 评测本身有噪声。** LLM-as-a-Judge 存在位置/冗长偏差；单次成功率不能代表多次一致性，tau-bench 用 pass^k 强调这一点 [36][38]。**应对：** 真实模型每臂至少 3 次运行；报告均值与置信区间；确定性测试优先；不以 PM 上下文变短作为胜判据。

**C9 当前 checkpoint 复用可能拿到过期状态。** `checkpoint_matches` 只比较 work_uid/work_id，不比较 `policy_version`，也不比较事实 revision [2]。**应对：** D4 的失效规则；v2 自由文本按 LegacySummary 读取，不静默复用。

**C10 指针/展开会增加轮次与漂移风险。** 证据定位符可能因文件移动、重命名、分支切换失效；展开会引入额外模型调用与延迟 [15][34]。**应对：** 句柄带 content_hash 与 valid_at；失效返回 unknown；每轮展开次数与 token 上限；缓存展开结果。

**C11 角色隔离可能藏掉 PM 真正需要的信息。** 部分上下文会让 PM 在缺少关键证据时做决定 [23]。**应对：** shared section 必带验收标准、约束、决策与最新失败；required-info omission 作为硬指标；PM 可展开证据；不因为隔离而隐藏未知项。

**C12 只在溢出时压缩已经太晚。** 如果只在 provider 报错后压缩，模型已经看过一个退化的轮次，且恢复成本更高。**应对：** warning 阈值提前触发 L0/预计算；溢出路径仍保留确定性 L0；二者都要测试。

## 设计决策（D1, D2...）

### 决策索引

| 决策 | 主题 | 主要依据 |
|---|---|---|
| D1 | 单一强制编译路径与每请求 attestation | [1][3][30][31][32][42] |
| D2 | 作用域优先、压缩后重投影、四态、不回退全量 | [1][2][3][5][42] |
| D3 | 分级压缩 L0–L3，L0 默认 | [8][9][12][13][14][15][16][17][19][40] |
| D4 | 结构化 checkpoint 与依赖失效 | [2][5][13][14][15][33][34] |
| D5 | 角色分区与 WorkerReceipt | [6][7][11][20][21][23][35] |
| D6 | 有效窗口、触发、熔断、批式清理 | [8][9][10][19][22][39] |
| D7 | 信任标签与指令权威 | [1][4][26][27][28][29] |
| D8 | 证据句柄与按需展开 | [6][15][16][20][34] |
| D9 | revision 与 digest 完整性 | [1][2][3][30][31] |
| D10 | 缓存感知的增量编译 | [2][9][10][13][22][33][39] |
| D11 | 取消、Work 切换与晚到结果 | [1][2][7] |
| D12 | 编译报告与可观测性 | [1][5][18] |

### D1 单一强制编译路径与每请求 attestation

**决策**：所有 Provider 请求只能由 `ContextCompiler::compile` 产出；`prepare_request`、`ensure_request_fits_context`、`compact_before_next_assistant_response` 不再自行拼消息或直接赋值 `context.messages`。编译器返回 `CompiledRequest { context, revision, attestation, report }`。分发层在发出请求前校验 attestation：digest 必须等于即将发送的编译结果；缺失或不匹配返回 typed error，零请求。每个请求一枚一次性 token，绑定 `(session, turn, purpose, digest)`；压缩、子代理、reviewer 各有自己的 token，不共享 slot。显式豁免清单保持 [1] §1.1 的四类路径，并在文档与 doctor 中可见；在 adapter 级 digest 落地前，不得宣称“所有请求均已 attestation”。

**理由**：作用域正确性是端到端属性；任何一个入口自行拼消息都会绕过 I1/I3/I10。attestation 把“编译器认为发了什么”和“实际发出去什么”绑定，便于复算和审计；一次性 token 防止并发压缩或子代理复用同一证明。

**依据**：[1] §1、§8、I1/I5/I10；[3] `prepare_request` 与 `ensure_request_fits_context` 的现状；[42] F-02；[30] in-toto 的链路证明思路；[31] 端到端论证；[32] fail-fast。

**反面证据与应对**：attestation 目前覆盖不到 adapter 的最终 wire body，`on_payload`/`before_provider_request` 在 digest 之后；恶意扩展仍可改包。应对：把该边界写进契约和测试（旁路必须失败），P3 增加 adapter 级 digest；在此之前只声称“编译/分发输入有证明”，不声称 wire 完整。并发请求共享 token 会导致错配；应对：token 绑定 purpose 与 digest，dispatcher 单次消费，测试覆盖并发。

**被否决的备选**：只靠 code review 和回归测试；在每个入口各自构造并校验 digest；把 attestation 放到 adapter 之后但仍允许无证明请求；为兼容旧路径保留“默认全量”的 silent fallback。

### D2 作用域优先、压缩后重投影、四态、不回退全量

**决策**：编译固定顺序为：投影 → 作用域 → 角色 section → 附件/证据 → 预算 → 裁剪/压缩 → 重新投影并重新作用域（最多 N=2 次）→ 最终 transform → revision + attestation。任何压缩、溢出恢复、hook/recovery 重新附加之后，都必须从投影与作用域重新开始；不得用 `build_session_projection()` 的全量结果替代。`ScopeStatus` 统一为四态 `LegacyChat/FocusRequired/Applied/Degraded`；`FocusRequired` 必须可写入 revision；`Degraded` 只有显式 `allow_degraded` 才允许，并记录 `degraded_reason`。压缩/溢出失败时返回 typed error 或 scoped L0 骨架，绝不发送全量。

**理由**：V1 的 F-02 表明溢出/压缩会丢掉 Work 作用域；只在入口检查一次不够，任何重写消息的步骤都可能把其它 Work 带回来。把作用域作为每次重写的起点，才能让 I1/I3/I11 成为可测试的不变量。四态统一后，revision 才能准确记录“为什么这次没有作用域”。

**依据**：[1] I1/I3/I11、§3、§4；[2] `scope_projection`、`scope_projection_with_history_for`、`resolve_scope`；[3] `prepare_request`/`compact_before_next_assistant_response`；[5] J1–J3；[42] F-02。

**反面证据与应对**：压缩失败会让本轮没有请求，用户看到错误；如果模型已经生成了部分输出，恢复成本更高。应对：L0 骨架仍然在作用域内，先尝试确定性路径；typed error 附带下一步（`/work use`、`/compact`、切换模型）与诊断；后台预计算在 warning 阈值提前做，降低硬失败概率。另一个反面是“自动猜测 Work 归属”看似更顺滑，但会把错误隐藏起来；应对：坚持 FocusRequired，自然语言焦点识别留到 V1.2 路线 [5] §8.1。

**被否决的备选**：压缩后直接使用全量 `build_session_projection()`；把 `LegacyChat` 当默认；用“提示词里说不要看别的 Work”代替结构隔离；在焦点缺失时自动选择最近 Work。

### D3 分级压缩 L0–L3，L0 默认

**决策**：压缩策略分四级，默认只开 L0：

- **L0 确定性**：旧工具观察掩码（保留句柄与适用 revision）；tool 对原子裁剪；重复读取去重（同路径同 hash 只保留最新）；结构化骨架（目标、约束、验收、当前阶段、最近 N 轮、pin 集、证据句柄）；pin 集保护。
- **L1 结构化 checkpoint**：模型只在 scoped 输入上填 typed 字段；校验失败回退 L0。
- **L2 混合**：L1 + L0 掩码；默认关闭，需评测门槛。
- **L3 provider-native**：不透明压缩块，记录 producer/model/prompt hash；跨 provider/模型失效；只能作为基线 section，不能成为唯一路径。

模型摘要不是事实来源；事实只来自账本与事实图。L1 的模型输出必须经过 schema 校验、证据可解析校验和 pin 集保留校验。

**理由**：掩码在多数测试设置中匹配或超过摘要，且成本更低 [19]；结构化字段比自由文本更可审计、可失效 [14][13]；确定性 L0 让单元测试可以字节复现，不依赖模型。把摘要降级为“字段填充器”可以保留其压缩能力，同时不把事实权威交给模型。

**依据**：[19] 修正后的结论；[8][9][10] 的阈值/清理；[12][13][14] 的结构化摘要；[15][16][17] 的 pointer/省略/回退；[40] provider-native；[20] 分层策略。

**反面证据与应对**：Gemini Flash（thinking）上掩码为 −4pp [19]；掩码可能删掉后续需要的细节；摘要可能把失败证据写丢。应对：按模型 profile 开关 L0-a；pin 集包含最新失败、反例、验收证据与未知项；证据句柄支持展开；L1 失败回退 L0；L2/L3 必须通过消融实验，不能默认开启。另一个反面是 provider-native 压缩不可审计；应对：只作为可选基线，保留本地 revision 与句柄。

**被否决的备选**：每步都调用 LLM 摘要；只用滑动窗口（丢任务状态）；纯向量检索替代编译（Work 状态不可检索）；把 provider compact 作为唯一策略；把摘要写入全局 compaction entry（跨 Work 污染）。

### D4 结构化 checkpoint 与依赖失效

**决策**：`WorkCheckpointV3` 必须包含 `schema_version`、`work_uid`、`work_revision`、`fact_revision`、`policy_version`、`strategy`、`producer`（model/prompt_hash/code_version）、`covered_entry_ids`、`covered_evidence`、typed state（`current_phase`、`completed`、`in_progress`、`pending`、`decisions`、`errors_and_fixes`、`unknowns`、`next_actions`）、`evidence` 句柄、`trust`、`token_estimate`、`created_at_ms`。失效规则：

- `work_revision` 或 `policy_version` 不匹配 → 整体重建，不复用决策。
- `covered_entry_ids` 缺失 → 整体重建，避免“摘要覆盖了不存在的消息”。
- `fact_revision` 不匹配 → 只复用 stable 字段（目标、约束、历史事实），决策与 `next_actions` 标 `needs_review`，受影响 section 重建。
- evidence hash 不匹配 → 标 `unavailable`，保留句柄并写入 `unknowns`，不静默使用旧内容。
- producer model 变化 → 重建或重新校验；不得跨模型静默复用。

v2 的自由文本 `summary` 只按 `LegacySummary` 读取，不当作决策，不静默复用；首次编译重建并保留旧 entry 供审计。迁移必须版本化、有备份、可回滚。

**理由**：当前 checkpoint 只有一个 `summary: String`，且 `checkpoint_matches` 只比较 uid/id，不比较 `policy_version` [2]；这会让旧摘要跨策略、跨事实版本复用。用户的核心痛点是“反复确认事实”的 token 成本 [7]；依赖失效能在不重建全部上下文的前提下保证正确性。结构化字段还让“未知项”成为一等公民，避免把猜测当结论。

**依据**：[2] `WorkContextCheckpoint`/`checkpoint_matches`/`latest_work_checkpoint`；[5] §11 的动态上下文不变量；[14] 结构化字段；[13] keepID/尾部；[15] 归档；[33] 声明依赖与局部失效；[34] 文件观察失效。

**反面证据与应对**：字段化会增加维护成本，模型可能把推测填进 `decisions`；应对：字段级 `source=observed|inferred`，`decisions` 必须带 evidence id，`unknowns` 必填，证据解析失败即降级。事实 revision 变化可能引发“失效风暴”；应对：依赖粒度到文件/符号/测试/Work，而不是全仓库；失效过多时退回 L0 骨架，而不是复用旧 checkpoint。跨模型复用可能改变行为；应对：producer 不匹配即重建。

**被否决的备选**：自由文本摘要 + 向量召回；每次全量重建（token 成本高）；把 checkpoint 当事实权威；只在 Work 切换时校验版本；把 checkpoint 写进全局 compaction entry。

### D5 角色分区与 WorkerReceipt

**决策**：按角色编译不同 section，而不是共享一条 transcript。共享 section（决策、约束、验收标准、当前阶段、最新失败）对所有角色只读；执行历史与证据按角色隔离：

| 角色 | 必带 | 禁止注入 |
|---|---|---|
| PM | 目标/约束/验收、当前阶段、带 revision 的事实、决策、未知项、Worker 回执、近期用户消息 | 原始工具日志、其它 Work、Worker 全量历史 |
| Worker | 任务切片、验收、约束、相关证据、自己的近期 transcript | 用户私聊、其它 Work、其它 Worker 的执行历史 |
| Sub-PM | 委派目标/边界/预算/验收、共享决策、其 Worker 的回执 | 全局聊天、其它 Sub-PM 的私有历史 |
| Reviewer | 验收标准、产物版本、证据定位、verifier data | PM 自述、Worker 自报的“已完成” |
| Compaction | 当前 Work 的 scoped 消息 | 其它 Work、未 scoped 的全局摘要 |

Worker 回执固定为 `{结论, 证据定位, 适用版本, 未知项, 预算}`，默认上限 2,000 tokens，证据句柄可展开；回执不是验收，提交不等于接受。第一版只开放一层 Sub-PM；更深递归被否决。

**理由**：用户明确要求 PM 只指挥思考、减少 Bash 原始输出进入 PM、优先抽象描述与关键结果 [7] 11-25。Codex guardian-context 证明按消费者声明 section scope 是可行的，并且必需证据缺失时可以 fail-closed [11]。Anthropic 的子 Agent 摘要（1,000–2,000 tokens）说明了“短回执 + 可回读”的可行性 [20]。但 Cognition 的反面证据表明，部分上下文会导致冲突决策 [23]；因此共享决策/约束/验收必须全局可见，隔离只针对执行历史与私有证据。

**依据**：[6] §3；[7] 11-25 原话；[11]；[20]；[21]；[23]；[35]。

**反面证据与应对**：过度隔离会让 PM 缺少做决定所需的信息；回执可能自报成功。应对：shared section 必带验收标准、约束、决策、最新失败与未知项；回执必须带证据定位和适用版本；验收由独立 verifier 做，不采信回执；PM 可按需展开证据；required-info omission 作为硬指标（见“验证与评测”）。Sub-PM 可能扩大权限；应对：委派时固定目标、范围、预算、验收，运行时裁决权限，不允许 Sub-PM 给自己盖章。

**被否决的备选**：所有角色共享全量 transcript；PM 直接读 Worker 原始日志；Worker 自报即验收；无限层级 Sub-PM；用多个 Agent 互相传话替代结构化回执。

### D6 有效窗口、触发、熔断、批式清理

**决策**：`effective_window = context_window − summary_reserve − safety_buffer`。`summary_reserve = max(configured_summary_cap, measured_p99)`；`safety_buffer` 默认 13,000（≥200k 窗口），小窗口按 `min(13,000, 5% × context_window)` 缩放。触发点只有两个：请求装配后的预检查、provider 溢出错误；不做每步压缩。阈值：

- `warn_at = effective_window − warning_buffer`（默认 20,000）：只做后台 L0 预计算与提示，不阻塞。
- `compact_at = effective_window`：阻塞并压缩。
- 压缩后必须降到 `compact_at − hysteresis`（默认 10% 窗口）以下，才允许下一次触发。
- 连续 3 次 L1/L2 失败 → 熔断，退回 L0 骨架并提示；用户显式 `/compact`、换模型或连续成功 N 次后复位。

裁剪按批进行，采用 `clear_at_least` 语义：一次清理必须达到最小 token 收益，避免逐条清理破坏缓存。pin 集不参与裁剪。

**理由**：Claude Code 的生产代码把有效窗口扣除摘要预留和 buffer，并用 3 次失败熔断，说明“直接用原始窗口”会低估真实可用空间 [8]。批式清理与 `clear_at_least` 是服务端 context editing 的成熟做法 [9][10]。掩码/清理的成本收益依赖模型与负载，所以阈值和 buffer 必须按模型 profile 配置，而不是硬编码。

**依据**：[8] 的常量与注释；[9][10] 的 `clear_at_least`/白名单/占位符；[19] 的成本结论；[22][39] 的缓存约束。

**反面证据与应对**：阈值可能误触发，导致不必要的压缩；缓存收益可能低于清理成本；熔断后上下文可能仍然过长。应对：用实测 p99 校准；warning 阈值只预计算不阻塞；报告 cache_eligible/cache_hit；熔断后先 L0 骨架，仍超窗则 typed error，绝不静默截断。另一个反面是“只在溢出时压缩”会太晚；应对：warning 阈值提前触发 L0，溢出仍保留确定性路径。

**被否决的备选**：每步压缩；用 `context_window` 原值作为阈值；无熔断无限重试；逐条清理；超窗后直接丢最旧消息；按字符数粗略估算 token。

### D7 信任标签与指令权威

**决策**：把“完整性”和“指令权威”分开建模：

```rust
enum Integrity { Trusted, TrustedConfig, VerifierData, UserData, Untrusted }
enum Authority { System, Developer, None }
enum DataScope { Work(WorkUid), Global }
struct TrustLabel { integrity: Integrity, authority: Authority, scope: DataScope }
```

只有 `Trusted`/`TrustedConfig` 可以获得 `System`/`Developer` 权威；`UserData`/`VerifierData`/`Untrusted` 永远 `None`。Work objective/acceptance/约束是 `UserData`，放在带来源的边界标签内；工具结果保持 tool role；hook additionalContext 是 `TrustedConfig`，允许成为 system 但必须转义；reviewer findings 是 `VerifierData`。摘要的标签按输入做 join：完整性取最小，scope 取最大（任一 Global 即 Global），`Authority` 一律 `None`。摘要不得把 untrusted 内容“洗白”为 trusted；revision 记录每个 ephemeral 的来源、级别、hash，不记录正文。

**理由**：I7/I8 只规定“不可信不得成为 system”和“Work 字段来自账本”，但没有建模“摘要继承信任”。如果不对摘要做污点传播，模型可以把工具输出里的注入内容总结成“结论”，再被当作可信上下文。Instruction Hierarchy、CaMeL、FIDES 都说明权威分层与信息流控制比单纯转义更可靠 [26][27][28]。provenance semirings 的 support set 可以用来记录“这段摘要由哪些输入支持”，但不存在一个现成的 “trust lattice” 可以直接照搬 [29]。

**依据**：[1] §6、I7/I8；[4] 的 Work 字段来源；[26][27][28]；[29] 修正后的支持集用法；[5] §11 的安全/审批约束。

**反面证据与应对**：标签是元数据，模型可能仍然遵循注入内容；转义只能防格式注入，不能防语义注入。应对：不可信内容永不提升；工具结果保持 tool role；摘要 join 取最小完整性；工具过滤/能力限制/沙箱由 runtime 与 permission 承担；verifier 检查关键结论。另一个反面是标签本身被内容改写；应对：标签由编译器生成，不从消息正文解析，revision 只记录标签与 hash。

**被否决的备选**：只做 XML 转义；把 Work objective 当 system；把工具输出当 user；相信“摘要已经净化”；用一个统一的 trust 分数代替 integrity/authority/scope 三个维度。

### D8 证据句柄与按需展开

**决策**：被压缩/掩码的内容必须留下 `EvidenceHandle { id, kind, locator, content_hash, work_uid, run_id, trust, valid_at, redaction }`。定位符支持 `session://`、`file://...@oid#Lx-Ly`、`test://`、`tool://`。编译器默认只注入句柄、摘要和很小的一段原文；展开通过受控的 `context_expand` 工具完成，默认每轮最多 2 次、每次最多 8k tokens，结果作为新的 ephemeral 重新进入信任标注与预算，不挤占主预算。展开只读，不执行工具，不允许借此接管 Worker。hash/revision 不匹配时返回 `unknown`，不静默使用旧内容。

**理由**：用户明确说“除非必须看的时候再去看原文或者代码” [7] 11-25；pointer/transcript 与 JIT 检索都支持“活动上下文小、证据可回读” [15][20]。如果压缩只给摘要而不留句柄，模型无法验证结论，也无法在需要时恢复失败细节。证据句柄还让 revision 能记录“这条结论依赖哪段原文的哪个版本”。

**依据**：[6] §3；[7] 11-25；[15] 的 pointer/归档；[16] 的观察省略；[20] 的 JIT；[34] 的观察过期问题。

**反面证据与应对**：展开会增加轮次与延迟；定位符可能漂移；展开可能重新引入注入内容或超预算。应对：每轮次数与 token 上限；content_hash + valid_at 校验；失效返回 unknown；展开结果继承原句柄的 trust 与 scope；展开预算单列；缓存展开结果。另一个反面是 PM 借展开接管执行；应对：`context_expand` 只读，执行仍走 Worker/runtime，权限由 approval 控制。

**被否决的备选**：默认注入全文；让模型自由读文件系统；把向量库当唯一证据源；展开即执行；压缩后不留句柄。

### D9 revision 与 digest 完整性

**决策**：digest 输入扩展为 `{messages, tools:[{name, description_hash, schema_hash}], model, profile, policy_version, work_uid}`，用 `kiana-json` 稳定序列化后 sha256；`ContextRevision` 记录 purpose/role/source/excluded/checkpoint/fact revisions/ephemeral 标签/token 估算/final_digest。digest 在最终 transform 之后计算；测试用同一函数对捕获请求复算。每个请求一枚一次性 attestation；并发压缩、子代理、reviewer 各自独立。RPC/print/interactive 不直接构造请求。

**理由**：当前 `dispatch_digest(messages, tool_names)` 只覆盖消息与工具名 [2]；工具描述、schema、模型、profile、policy 变化都会改变模型行为，却不改变 digest。没有完整 digest，attestation 无法证明“发出去的请求就是这个 revision”。端到端论证要求完整性在端点校验 [31]；in-toto 的链路证明要求每一步的输入输出可复算 [30]。

**依据**：[1] §8、I5/I8；[2] `dispatch_digest`/`wire_digest`；[3] 现有 revision 记录；[30][31]。

**反面证据与应对**：每轮哈希完整工具 schema 有成本；工具顺序不稳定会让 digest 抖动；digest 变化会导致缓存失效。应对：工具定义按名称稳定排序，预计算 `description_hash`/`schema_hash` 并复用；digest 只算一次；把 digest 变化作为缓存 miss 的显式原因记录。另一个反面是 attestation 覆盖不到 adapter；应对：明确声明边界，P3 增加 adapter 级 digest，测试旁路失败。

**被否决的备选**：只 hash messages；只把 digest 写日志；多个请求共享一个 token；在 adapter 之后才校验；把 `on_payload` 的修改当作已覆盖。

### D10 缓存感知的增量编译

**决策**：编译布局按“稳定前缀 → 半稳定 → 易变尾部”组织：system/developer、排序后的工具定义、Work 稳定头在前缀；事实/决策/checkpoint 居中；近期消息、当前消息、ephemeral 在尾部。裁剪与压缩只改尾部或替换半稳定段；checkpoint 以新 entry 追加，不修改原始 JSONL。checkpoint 复用键 = `(work_uid, work_revision, fact_revision, policy_version, covered_entry_ids, producer_hash)`；不匹配就重建。`CompileReport` 记录 `cache_eligible`/`cache_hit`/重建原因。缓存优化不得以正确性为代价；Work 切换允许 miss 并记录原因。

**理由**：prompt caching 要求前缀完全一致才命中 [39]；Manus 把 KV-cache 命中率列为核心指标，并主张 append-only、mask 而不是 remove [22]。如果每轮重排消息、把时间戳/随机 id 放进前缀，缓存会持续失效，压缩省下的 token 可能被缓存写入成本抵消。依赖键复用 checkpoint 可以避免“为了缓存复用旧 Work 内容”这种错误做法。

**依据**：[22][39]；[9][10] 的批式清理；[2] I2（JSONL 永不删改）与 checkpoint；[13] 的 keepID/尾部；[33] 的依赖键思路。

**反面证据与应对**：作用域裁剪本身会改变前缀；Work 切换必然 miss；checkpoint 替换半稳定段也会 miss。应对：把可变内容放尾部；测量 hit ratio 与总成本；Work 切换接受 miss；不为了缓存跨 Work 复用；报告 miss 原因。另一个反面是缓存指标诱导过度优化；应对：正确性测试与 canary 是硬门禁，缓存只是次级指标。

**被否决的备选**：每轮重排消息；把时间戳/随机 id 放 system；为了缓存复用跨 Work 内容；修改原始 JSONL 以“整理”上下文。

### D11 取消、Work 切换与晚到结果

**决策**：编译、压缩、展开都接收 `CancellationToken` 并显式传递；Work 切换、会话关闭、新 turn 抢占时取消在途编译。后台预计算只允许在 `warn_at` 触发，读取不可变快照，不写会话；结果在下一次编译时用 `work_revision`/`covered_entry_ids` 校验，不匹配即丢弃并记录。晚到的 checkpoint 不得覆盖新 Work。禁止用轮询或超时替代取消语义。

**理由**：Kiana 运行在单线程 `LocalSet` 上，Work 切换与后台压缩交错时，晚到结果最容易污染新 Work；I3/I11 要求压缩后仍然只含当前 Work。取消是项目已有的显式语义，不能靠“等它跑完再判断”。A→B→A 场景要求 A 的旧结果正确归档、不能覆盖 B 的状态 [7]。

**依据**：[1] I3/I11；[2] checkpoint 与 branch history；[7] 的 A→B→A 场景；项目约束中的 `CancellationToken` 用法。

**反面证据与应对**：取消会浪费已经发生的摘要 token；重新编译会增加延迟。应对：只在 warning 阈值预计算；先做 L0 再决定是否 L1；取消时记录已花费 token；对频繁切换设置预算/提示。另一个反面是“后台写完再校验”看似简单；应对：校验失败必须丢弃，不能“尽量合并”。

**被否决的备选**：全局压缩队列；后台无版本校验写回；用轮询/超时替代取消；把晚到结果合并进新 Work 的 checkpoint。

### D12 编译报告与可观测性

**决策**：每次编译产出 `CompileReport`：各阶段耗时、策略、输入/输出 token 估算、pin 数、掩码数、按原因分类的丢弃数、checkpoint id、模型调用次数、cache 指标、错误。报告只含元数据，不含消息正文或 PII；写入 telemetry，模型不可见。评测与 doctor 共用该报告。没有报告就不允许上线新的压缩策略。

**理由**：压缩策略如果没有可观测输出，就无法判断“省了 token 但丢了证据”还是“多花了一次模型调用但恢复了正确性”。AG2 的 verifier 用策略报告对比边界；V1.1 的指标也需要编译级数据 [18][5]。报告不进入模型上下文，避免污染。

**依据**：[1] §8 revision；[5] §9 指标；[18] 策略报告；[8] 的失败计数思路。

**反面证据与应对**：报告可能带来开销或泄露路径信息；应对：只存元数据、路径脱敏、采样；报告不写消息正文。另一个反面是报告字段太多没人看；应对：固定核心字段，评测/doctor 各自取子集。

**被否决的备选**：只写日志字符串；把报告塞进模型上下文；没有指标就上线压缩策略；记录完整消息正文。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// 新 crate: crates/kiana-context
// 只放纯类型与纯函数，不依赖 kiana-session 的 !Send 运行时状态。

pub enum RequestPurpose {
    PmTurn,
    WorkerTurn { worker_id: WorkerId },
    SubPmTurn { scope: DelegationScope },
    ReviewerTurn { target: RunRef },
    Compaction { trigger: CompactionTrigger },
    BranchSummary,
    BugReport,
}

pub enum RoleProfile { Pm, Worker, SubPm, Reviewer, Compaction }

pub struct CompileInput<'a> {
    pub conversation_id: ConversationId,
    pub purpose: RequestPurpose,
    pub role: RoleProfile,
    pub work: Option<&'a WorkSnapshot>,       // 只读；含 work_uid/work_id/owner/lifecycle/runs
    pub focus: FocusState,
    pub facts: &'a FactRevisionSet,           // 只读；编译器不判定事实真伪
    pub receipts: &'a [WorkerReceipt],
    pub memory: &'a [MemoryCandidate],
    pub hooks: &'a [HookContext],
    pub evidence: &'a [EvidenceHandle],
    pub budget: Budget,
    pub policy: &'a CompilePolicy,
}

pub struct CompiledRequest {
    pub context: AgentContext,                // 最终消息 + 工具
    pub revision: ContextRevision,
    pub attestation: RequestAttestation,
    pub report: CompileReport,
}

pub trait ContextCompiler {
    async fn compile(
        &self,
        input: CompileInput<'_>,
        cancel: &CancellationToken,
    ) -> Result<CompiledRequest, ContextCompileError>;
}

pub enum ContextCompileError {
    FocusRequired { works: Vec<WorkRef> },
    ScopeUnavailable { reason: String },
    AttestationMissing,
    AttestationMismatch { expected: Digest, actual: Digest },
    BudgetExceeded { effective_window: u32, estimated: u32 },
    CompressionFailed { strategy: CompactionStrategy, reason: String },
    EvidenceUnavailable { id: EvidenceId, reason: String },
    Cancelled,
}
```

```rust
pub struct WorkCheckpointV3 {
    pub schema_version: u32,                  // 3
    pub work_uid: WorkUid,
    pub work_revision: u64,
    pub fact_revision: u64,
    pub policy_version: u32,                  // 编译器策略版本
    pub strategy: CheckpointStrategy,         // Skeleton | StructuredLlm | Hybrid | ProviderNative
    pub producer: ProducerRef,                // model + prompt_hash + code_version
    pub covered_entry_ids: Vec<EntryId>,
    pub covered_evidence: Vec<EvidenceId>,
    pub state: CheckpointState,
    pub evidence: Vec<EvidenceHandle>,
    pub trust: TrustLabel,
    pub token_estimate: u32,
    pub created_at_ms: u64,
}

pub struct CheckpointState {
    pub current_phase: String,
    pub completed: Vec<CompletedItem>,
    pub in_progress: Vec<InProgressItem>,
    pub pending: Vec<PendingItem>,
    pub decisions: Vec<DecisionRecord>,       // 必须带 evidence id 与 source
    pub errors_and_fixes: Vec<FailureRecord>, // 不因压缩而丢
    pub unknowns: Vec<UnknownRecord>,         // 没有未知项也要显式为空
    pub next_actions: Vec<NextAction>,        // 建议，不是调度指令
}

pub struct EvidenceHandle {
    pub id: EvidenceId,
    pub kind: EvidenceKind,                   // SessionEntry | FileRange | TestRun | ToolCall | Diff
    pub locator: Locator,                     // session:// file://...@oid#Lx-Ly test:// tool://
    pub content_hash: [u8; 32],
    pub work_uid: WorkUid,
    pub run_id: Option<RunId>,
    pub trust: TrustLabel,
    pub valid_at: RevisionRef,                // work/fact revision 或 git oid
    pub redaction: Redaction,
}

pub struct WorkerReceipt {
    pub worker_id: WorkerId,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub conclusion: String,
    pub evidence: Vec<EvidenceHandle>,
    pub applicable_version: RevisionRef,      // 回执适用的产物/代码版本
    pub unknowns: Vec<UnknownRecord>,
    pub budget_used: BudgetUsage,
    pub produced_at_ms: u64,
}
```

```rust
pub enum Integrity { Trusted, TrustedConfig, VerifierData, UserData, Untrusted }
pub enum Authority { System, Developer, None }
pub enum DataScope { Work(WorkUid), Global }

pub struct TrustLabel {
    pub integrity: Integrity,
    pub authority: Authority,
    pub scope: DataScope,
}

impl TrustLabel {
    // 摘要：完整性取最小，scope 取最大，authority 一律 None。
    pub fn join_summary(labels: impl Iterator<Item = TrustLabel>) -> TrustLabel {
        // 省略具体实现；排序表在 kiana-context::trust 中固定并用快照测试锁定。
        unimplemented!()
    }
}
```

```rust
pub struct ContextRevision {
    pub revision_id: RevisionId,
    pub conversation_id: ConversationId,
    pub purpose: RequestPurpose,
    pub role: RoleProfile,
    pub profile_version: u32,
    pub work_uid: Option<WorkUid>,
    pub run_id: Option<RunId>,
    pub focus_applied: bool,
    pub scope_status: ScopeStatus,            // LegacyChat | FocusRequired | Applied | Degraded
    pub source_entry_ids: Vec<EntryId>,
    pub excluded_entries: Vec<EntryId>,
    pub checkpoint: Option<CheckpointRef>,
    pub fact_revisions: Vec<FactRevisionRef>,
    pub ephemerals: Vec<EphemeralRef>,        // 来源 + 信任 + hash，不含正文
    pub token_estimate: u32,
    pub final_digest: Digest,
    pub created_at_ms: u64,
}

pub fn dispatch_digest(
    messages: &[Message],
    tools: &[ToolDef],
    model: &str,
    profile: RoleProfile,
    policy_version: u32,
    work_uid: Option<&WorkUid>,
) -> Digest {
    let v = kiana_json::json!({
        "messages": messages,
        "tools": tools.iter().map(|t| kiana_json::json!({
            "name": t.name,
            "description_hash": t.description_hash,
            "schema_hash": t.schema_hash,
        })).collect::<Vec<_>>(),
        "model": model,
        "profile": profile,
        "policy_version": policy_version,
        "work_uid": work_uid,
    });
    sha256(kiana_json::stringify(&v).as_bytes())
}
```

编译主循环（伪代码）：

```rust
async fn compile(input: CompileInput<'_>, cancel: &CancellationToken)
    -> Result<CompiledRequest, ContextCompileError>
{
    // 1. 只读快照；任何写操作都不在编译器内发生
    let projection = sessions.build_session_projection(input.conversation_id)?;
    // 2. 作用域；FocusRequired/Degraded 在这里 fail-closed
    let scope = work_context::scope_projection(projection, input.focus)?;
    // 3. 角色 section；共享决策/约束/验收 + 隔离执行历史
    let sections = profiles::for_role(input.role).collect(&scope, &input)?;
    // 4. 附件与证据句柄；ephemeral 每次重建都重新附加
    let mut draft = assemble(sections, input.hooks, input.memory, input.receipts, input.evidence);
    // 5. 预算与 L0 确定性裁剪；tool 对原子；pin 集不参与
    let effective = input.policy.effective_window(input.model);
    let mut view = trim::l0(draft, &input.policy.pins, effective)?;
    // 6. 超窗：L0 -> L1/L2 -> 重新投影并重新作用域；最多 N 次
    let mut rounds = 0;
    while estimate(&view) > effective {
        cancel.check()?;
        rounds += 1;
        if rounds > input.policy.max_compaction_rounds {
            return Err(ContextCompileError::BudgetExceeded { effective_window: effective, estimated: estimate(&view) });
        }
        let checkpoint = compressor.compress(&view, &input.policy, cancel).await?;
        let projection = sessions.build_session_projection(input.conversation_id)?;
        let scope = work_context::scope_projection(projection, input.focus)?;
        view = assemble_from_checkpoint(scope, checkpoint, &input)?;
    }
    // 7. 最终 transform 由 session wrapper 执行；attestation 覆盖 transform 之后
    let context = session_wrapper.transform(view)?;
    // 8. digest + revision + attestation；每次请求独立 token
    let digest = dispatch_digest(&context.messages, &context.tools, &input.model,
                                  input.role, input.policy.policy_version,
                                  input.work.map(|w| &w.work_uid));
    let attestation = dispatch_ledger.issue(input.purpose, digest)?;
    Ok(CompiledRequest { context, revision: build_revision(...), attestation, report: ... })
}
```

约束：

- 所有写入磁盘、发给模型或进入协议流的 JSON 走 `kiana-json`；不得直接 `serde_json::to_string`。
- checkpoint 只追加为新 custom entry，不修改原始 JSONL；原始消息仍可按 entry id 审计。
- 编译器核心不持有 `!Send` 状态；需要 SessionManager/WorkStore 的适配放在 `kiana-session`，在 `LocalSet` 上运行。
- 取消用 `CancellationToken` 显式传递；不得用 sleep/超时轮询。

## 与其他模块的接口

| 模块 | 方向 | 契约 | 失败语义 |
|---|---|---|---|
| `kiana-session::SessionManager` | 编译器读 | `build_session_projection()` 返回不可变投影；checkpoint 以 custom entry 追加 | 投影失败 → typed error，零请求 |
| `kiana-session::work_store` | 编译器读 | `WorkSnapshot`（uid/id/owner/lifecycle/runs/decisions/acceptance）；`select_tip_run`；只读 | 账本不可读/owner 不匹配 → `ScopeUnavailable` |
| fact-version-graph | 编译器读 | `FactRevisionSet`、`resolve(EvidenceId)`、`valid_at`；编译器只消费 revision | 事实不可用 → 标 unknown，不静默复用旧结论 |
| memory-rag | 编译器读 | 只提供候选与 provenance/trust；不直接写消息 | 候选超预算 → 丢弃并记录 |
| pm-orchestrator | 双向 | 传入 purpose/role、pinned decisions；接收 `CompileReport`；不直接改 message list | 请求越权/缺焦点 → typed error |
| worker-runtime | 编译器读 | 返回 `WorkerReceipt`（结论/证据/版本/未知项/预算），不返回全量 transcript | 回执缺字段 → 拒绝；证据不可解析 → unknown |
| verification | 编译器读 | 验收标准、产物版本、verifier evidence；`Unverified` 不等于 `Passed` | 证据版本不匹配 → 标 stale |
| provider-adapter | 编译器写/适配器校验 | 接收 `CompiledRequest`；校验并消费 attestation；最终 wire transform；adapter digest 为 P3 缺口 | digest 不匹配 → 零请求 |
| hooks/extensions | 编译器读 | 只接收 `TrustedConfig` 上下文；`on_payload` 在 digest 之后，属于声明豁免 | 越权来源 → 丢弃/拒绝 |
| `kiana-config` | 编译器读 | 阈值、buffer、策略 allowlist、展开预算、profile；不读环境变量旁路 | 配置非法 → 启动失败/typed error |
| telemetry/eval | 编译器写 | `CompileReport` 只含元数据，不含正文/PII | 采样/脱敏 |

Work 身份与所有权决定编译器的边界：`work_uid` 是全局规范身份，`work_id` 只在会话内稳定；同一 Work 只有一个可写 owner 会话；`fork_copy` 生成新 uid，不能自动继承旧 checkpoint；`fork_reference` 只读，编译器只能渲染引用视图；detached 引用不注入；import 必须重绑或显式 detached；零 Run 与多 Run 用 `select_tip_run` 选择状态；lifecycle 的 `Submitted` 不等于 `Accepted`，`Unverified` 仍是 submitted。上述规则来自 [4] 的 W1–W6 与实施状态，编译器不得自行猜测。

RPC/print/interactive 不直接构造请求：它们调用同一个编译器，或在没有 Work 的 LegacyChat 下走显式 `legacy on` 的完整投影。自定义 `stream_fn` 必须经过同一 wrapper；旁路必须因 attestation missing 而失败。

## Kiana 现状差距与落地切入点

### 差距

| 编号 | 能力 | 现状 | 差距 | 落点 |
|---|---|---|---|---|
| G1 | 单一编译器 | [1] §1 已裁决 `compile_request_view`；[3] 仍以 `prepare_request` 编排，`ensure_request_fits_context` 直接写 `context.messages = refreshed.messages.clone()` | 编排未收敛为单一类型；压缩不在编译器循环内；存在旁路风险 | `kiana-context` + `kiana-session` |
| G2 | 角色投影 | [3] `RequestPurpose` 只有 `MainTurn/SubagentTurn/Compaction/BranchSummary/BugReport`；[2] `ContextRevision.role` 固定为 `request` | 无 PM/Worker/Sub-PM/Reviewer profile；无 section registry | `kiana-context` + `kiana-session` |
| G3 | checkpoint 结构 | [2] `WorkContextCheckpoint { summary: String, ... }`；`checkpoint_matches` 只比 uid/id | 无 typed state、证据、revision、producer、strategy；旧 checkpoint 可被跨策略复用 | `kiana-context` + 迁移 |
| G4 | 确定性压缩 | [3] 只有 `enforce_aggregate_tool_result_budget` 与自动压缩 | 无 L0 掩码/骨架/去重；无 pin 集；无批式清理 | `kiana-context` |
| G5 | 触发与熔断 | [3] `exceeds_compaction_threshold` 用 `model.context_window` 与 settings reserve | 未扣摘要 p99/预留；无 warning/hysteresis/breaker | `kiana-context` + `kiana-config` |
| G6 | 溢出回退 | [3] 失败返回 typed error 或 auto-compact 重试 | 无确定性 L0 溢出路径；存在回退全量的风险 | `kiana-context` |
| G7 | digest | [2] `dispatch_digest(messages, tool_names)` | 不含工具描述/schema/model/profile/policy | `kiana-context` |
| G8 | 证据展开 | 无 evidence store；V1.1 评审指出 `search_history` 未实现 [7] | 无句柄/展开；压缩后无法回读 | `kiana-context` + `kiana-session` |
| G9 | provider-native | [2][3] 无 opaque compaction 表示 | 无法复用服务端压缩；跨 provider 不可移植 | `kiana-context` |
| G10 | 信任 | [1] §6 有信任表；[2] `ContextRevision` 无 ephemeral 标签字段 | 摘要信任 join 未建模；无 authority 维度 | `kiana-context` |
| G11 | 取消/晚到 | [1] 每请求独立 token；[3] 无 Work 切换取消与晚到丢弃 | 后台压缩可能写入错误 Work | `kiana-session` |
| G12 | 报告/缓存 | [3] 无 `CompileReport`/cache 指标 | 无法评估压缩收益与缓存成本 | `kiana-context` + telemetry |
| G13 | 四态 | [2] `ScopeStatus` 只有 `LegacyChat/Applied/Degraded`，`FocusRequired` 由 `ContextScopeError` 表达 | revision 无法记录 FocusRequired；四态需统一 | `kiana-context` |
| G14 | 迁移 | [2] `WORK_CONTEXT_POLICY_VERSION=2` | checkpoint v2 无 schema 版本迁移；需 v3 + 兼容读取 | `kiana-session` + 迁移测试 |

### 落地切入点

**新 crate：`crates/kiana-context`。** 放大纯类型与纯函数：`RequestPurpose`、`RoleProfile`、`TrustLabel`、`EvidenceHandle`、`WorkCheckpointV3`、`CompilePolicy`、`CompileReport`、`dispatch_digest`、`trim/mask`、checkpoint 有效性、section 声明。它不依赖 `kiana-session`，避免与 `!Send` 运行时耦合；`kiana-session` 依赖它，实现 `ContextCompiler` 并持有 `AgentContext`。如果 `AgentContext` 造成依赖环，`CompiledRequest` 留在 `kiana-session`，`kiana-context` 返回 `CompiledParts`（sections + revision + digest input），接口语义不变。

**`crates/kiana-session`。** 保留 SessionManager、WorkStore、Provider dispatch、`LocalSet` 编排；把 `prepare_request`/`ensure_request_fits_context`/`compact_before_next_assistant_response` 的拼装逻辑迁入编译器；`ensure_request_fits_context` 不再直接赋值消息。checkpoint 写入仍走 SessionManager 的 custom entry。

**`crates/kiana-config`。** 新增 `[context]` 策略：`summary_max_tokens`、`safety_buffer_tokens`、`warning_buffer_tokens`、`hysteresis_tokens`、`max_compaction_rounds`、`max_consecutive_failures`、`expansion_max_calls/tokens`、`strategies`。走 settings 源，不走环境变量旁路；A/B 类按现有 env registry 处理。

**`kiana-json`。** checkpoint、digest、任何落盘 JSON 都走 `kiana_json::stringify`/`sort_js_keys`；不得直接 `serde_json`。已有 policy_version=2 的数据必须版本化迁移、可回滚。

### 分阶段

| 阶段 | 内容 | 门禁 |
|---|---|---|
| P0 | 新建 `kiana-context` 骨架、类型、golden/property 测试；无行为变化 | `cargo check`/`nextest -p kiana-context`；快照锁定 schema |
| P1 | 单一编译路径；purpose/role 接线；digest v2；checkpoint 失效校验；四态统一 | T1/T3/T4/T5/T6/T9/T13/T14 全绿；无 canary 泄漏 |
| P2 | L0 掩码/骨架/去重 + pin 集 + tool 对原子 + 触发/熔断；checkpoint v3 + v2 迁移 | T2/T7/T8/T10/T17 全绿；L0 token 收益 ≥30% 且验收非劣 |
| P3 | WorkerReceipt + 角色 profile + 证据句柄/展开 + provider-native + cache 报告 | T11/T12/T15/T16/T18 全绿；required-info omission = 0 |

每阶段先跑单 crate 测试（`cargo nextest run -p kiana-context`、`-p kiana-session`），合并前再跑 workspace `--profile ci`；已知时序 flake 按项目约定重试两次并确认。注释/文档类改动只用 `cargo fmt --check`，不运行 `cargo fmt` 改文件。新增 crate 不新增外部依赖，需同步 `ARCHITECTURE.md` 附录 A 与 workspace 成员列表。

## 验证与评测

### 确定性测试

| 编号 | 场景 | 断言 | 类型 |
|---|---|---|---|
| T1 | A→B→A 切换 | A 请求不含 B canary；revision 与 payload digest 一致；A 复用 A checkpoint | 集成 |
| T2 | 压缩后溢出 | 压缩后仍只含 A；无全量回退；重建次数 ≤2；仍超窗返回 typed error | 集成 |
| T3 | 压缩失败 | mock provider 调用数为 0 或仅 L0；不得发全量 | 单元+集成 |
| T4 | `work_revision` 变化 | 旧 checkpoint 不复用；决策重建；旧 entry 保留供审计 | 单元 |
| T5 | `fact_revision` 变化 | stable 字段可复用；决策/next_actions 标 `needs_review`；受影响 section 重建 | 单元 |
| T6 | `policy_version` 变化 | checkpoint 拒绝；重建 | 单元 |
| T7 | v2→v3 迁移 | 旧 summary 只读为 `LegacySummary`；不参与决策；备份可回滚 | 迁移 |
| T8 | tool 对原子性 | 10k 随机序列裁剪后 0 孤儿 toolResult/toolCall | 属性测试 |
| T9 | pin 集 | 最新失败、验收证据、未知项、当前决策在每次压缩后仍在 | golden |
| T10 | 信任 | untrusted 不入 system；`<system>`/`</work-context>` 转义；摘要继承最小完整性 | 单元 |
| T11 | 角色隔离 | PM 无 Worker 原始日志/其它 Work；Worker 无用户私聊；Reviewer 无 PM 自述 | 集成 |
| T12 | WorkerReceipt | 缺证据/版本/未知项 → 拒绝；证据不可解析 → unknown | 单元 |
| T13 | digest 完整性 | 工具描述/schema/model/profile/policy 任一变化均改变 digest | 单元 |
| T14 | attestation | 缺失/不匹配 → 0 请求；并发 token 不同；旁路 `stream_fn` 失败 | 集成 |
| T15 | 取消/晚到 | Work 切换取消在途压缩；晚到结果丢弃并记录 | 异步 |
| T16 | 缓存前缀 | 连续 PM turn 的稳定前缀 hash 相同；裁剪只动尾部 | golden |
| T17 | 确定性 | 同输入同策略两次编译字节相同 | golden |
| T18 | 展开边界 | 超调用/超 token 拒绝；hash 不匹配 → unknown；展开结果信任继承 | 集成 |

### 评测指标

| 指标 | 定义 | 采集 | 初始门槛 |
|---|---|---|---|
| 独立验收率 | 通过独立 verifier 的任务 / 总任务 | 真实任务三臂对照 | 主指标；Work-Centric 不低于基线 |
| 误判完成率 | 声称完成但 verifier 失败 / 声称完成 | 真实任务 | 越低越好；不得高于基线 |
| 作用域泄漏率 | 请求中出现其它 Work canary 的请求 / 总请求 | 确定性测试 | 必须为 0 |
| 必需信息缺失率 | PM 请求缺少验收/约束/最新失败/未知项的请求 / 总请求 | 确定性测试 | 必须为 0 |
| 上下文污染率 | 其它 Work token / 总 token | 编译报告 | 越低越好；有 canary 时单独看 |
| 每成功 Work token | 总 token / 验收通过任务 | 真实任务 | 报告均值与 CI |
| 端到端时间 | 从派工到验收的时间 | 真实任务 | 报告均值与 CI |
| 缓存命中率 | cached input tokens / eligible input tokens | 编译报告 | 连续 PM turn ≥80%（除切换/工具变更） |
| 编译开销 | 编译器自身 p50/p95 耗时 | 编译报告 | L0 p95 ≤50ms；L1 只多一次模型调用 |
| 过期事实复用率 | 使用旧 revision 且未标 `needs_review` 的决策 / 决策总数 | 编译报告 + 审计 | 必须为 0 |
| 恢复正确率 | A→B→A 正确恢复次数 / 切换次数 | 场景测试 | 必须全对 |
| pass^k | k 次重复全部成功的任务比例 | 真实任务 | 与单次成功率一起报告 |

### 三臂对照与消融

- **Arm A**：单 Agent，线性历史 + 全局压缩。
- **Arm B**：线性历史 + 同样的压缩，但没有 Work 隔离（“只压缩不隔离”）。
- **Arm C**：Work-Centric（本设计）。
- **Arm D**：Work-Centric 但只隔离不压缩。
- **Arm E**：Work-Centric 但只压缩不隔离（与 B 的区别是保留 Work 账本但不投影）。

控制：同一个 DeepSeek 模型、相同仓库快照、相同验收标准、相同任务集；每臂至少 3 次运行，报告均值与 95% 置信区间；先用确定性测试验证隔离、过期证据、无关修改不触发重查，再跑真实任务。主指标是独立验收率；次要指标是误判完成率、总 token、端到端时间、pass^k、必需信息缺失率、污染率。**不以 PM 上下文变短作为胜判据** [6] §6。

可证伪条件：

1. 若 T1/T8/T10/T14 任一失败，或确定性测试出现任何 canary 泄漏，本设计不成立，阻止发布。
2. 若 L0 在固定回放集上 token 收益 <30%，且验收无提升，则不宣称“压缩省 token”，只保留隔离收益。
3. 若 Arm C 相对 Arm B 的独立验收率没有提升（95% CI 下界低于 −2pp），则 Work-Centric 的价值未被证明，不能以“上下文更短”替代验收证据。
4. 若 Arm D ≈ Arm C，说明压缩贡献有限，暂缓 L1/L2；若 Arm E < Arm C，说明隔离是主要收益，优先修隔离而不是加摘要。
5. 若 Arm C 的每成功 Work token 或端到端时间显著高于 B 且验收无提升，则默认关闭 L2/L3，只保留 L0 + 隔离。
6. 若 required-info omission >0，或 PM 因隔离缺少关键证据导致验收下降，先修 shared section/展开，而不是回退到全量历史。

## 未解决风险

| 编号 | 风险 | 影响 | 缓解 | 残余 |
|---|---|---|---|---|
| R1 | checkpoint 字段由模型填写，可能“看起来合理但错误” | 错误决策、错误派工 | 字段级 source、evidence 可解析校验、unknowns 必填、verifier 独立检查 | 仍可能有未被证据覆盖的推断 |
| R2 | pin 集是启发式，可能漏掉后续才显得关键的细节 | 压缩后无法恢复 | 证据句柄 + 展开；pin 超预算时硬失败而非静默丢弃 | 展开仍可能找不到已删除的外部内容 |
| R3 | attestation 覆盖不到 adapter 最终 wire body | 恶意扩展/钩子可改包 | 声明豁免；P3 adapter digest；旁路测试 | 在 P3 前存在窗口 |
| R4 | 缓存收益可能低于裁剪/重建成本 | 成本上升 | 记录 cache 指标；Work 切换接受 miss；批式清理 | 不同 provider 计价差异大 |
| R5 | 证据定位符漂移（文件移动、分支切换、外部内容变化） | 展开失败或拿到旧内容 | content_hash + valid_at；失效标 unknown | 外部世界无法完全冻结 |
| R6 | 角色隔离过度，PM 缺少关键信息 | 决策质量下降 | shared section 必带验收/约束/最新失败；required-info omission 硬指标；可按需展开 | 共享与隔离的边界需要真实任务调参 |
| R7 | 事实 revision 变化引发失效风暴 | 频繁重建、成本上升 | 依赖粒度到文件/符号/测试/Work；失效过多退回 L0 骨架 | 事实图粒度不够时仍会风暴 |
| R8 | provider-native 压缩不透明、锁定 provider | 不可审计、迁移困难 | 只作可选基线；记录 producer；跨 provider 失效 | 无法审计服务端内部 |
| R9 | 真实模型评测噪声大、样本不足 | 结论不可靠 | 每臂 ≥3 次、pass^k、CI、确定性测试优先 | 任务集代表性有限 |
| R10 | 单线程 `LocalSet` 上编译/压缩阻塞事件循环 | 交互卡顿 | 纯核心 + 既有异步模型调用 + CancellationToken | 摘要调用仍占时间 |
| R11 | 新 crate 与 `kiana-session` 类型重复/依赖环 | 维护成本 | `CompiledRequest` 可留在 session；core 只放纯类型；接口测试 | 边界需要持续守护 |
| R12 | v2→v3 迁移不完整或不可回滚 | 旧会话丢失摘要 | 备份、版本化迁移、LegacySummary 只读、迁移测试 | 旧数据语义无法完全恢复 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

核查规则：`exists=false` 或 `claim_status=wrong` 的条目不作为依据；有 correction 的按修正后内容使用；`unverifiable` 只进文末附录，不支撑任何决策。

1. `docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md`，§1–§9 — **已核实**（本地全文）
2. `crates/kiana-session/src/work_context.rs`，`WorkContextCheckpoint`、`checkpoint_matches`、`ScopeStatus`、`dispatch_digest`、`work_context_attachment_inner` — **已核实**（本地全文）
3. `crates/kiana-session/src/agent_session/request.rs`，`prepare_request`、`ensure_request_fits_context`、`exceeds_compaction_threshold`、`attach_recovery_context` — **已核实**（本地全文）
4. `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`，身份表、W1–W6、`select_tip_run`、生命周期、v1→v2 迁移 — **已核实**（本地全文）
5. `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md`，§8.1 自然语言焦点路线、§9 指标、§11 评审补充 — **已核实**（本地全文）
6. `Kiana_Work_设计想法总览.md`，§1 用户方向、§3 分层、§4 历史建议、§6 证伪计划 — **已核实**（本地全文）
7. `Kiana_Work_对话记录.md`，11-08/11-25 原话、V1.1 评审往来；其中的外部论文数字为历史转述，未在本轮逐条复核 — **已核实**（本地；转述部分见未核实附录）
8. `reference_project/ClaudeCode/src/services/compact/autoCompact.ts:20-75`，摘要上限 20,000、p99.99 17,387、buffer 13,000、连续失败 3 次 — **已核实**（抽查）
9. `reference_project/ClaudeCode/src/services/compact/apiMicrocompact.ts:35-54`，`clear_tool_uses_20250919`、`clear_at_least`、`exclude_tools`、`clear_thinking_20251015` — **已核实**（grep 核对）
10. `reference_project/ClaudeCode/src/services/compact/microCompact.ts`，`[Old tool result content cleared]`、工具白名单、`estimateMessageTokens` — **已核实**（grep 核对）
11. `reference_project/codex/codex-rs/guardian-context/src/lib.rs:160-190,300-408`，`ContextTarget`、`SectionScope`、`SectionRegistry`、必需证据缺失返回 Err — **已核实**（抽查 + grep）
12. `reference_project/codex/codex-rs/core/src/compact.rs:69,90-123,394-442`，`COMPACT_USER_MESSAGE_MAX_TOKENS = 20_000`、replacement history、summary prefix — **已核实**（grep）
13. `reference_project/opencode/packages/core/src/session/compaction.ts:41-161,211-217`，`keepID`、尾部保留、近阈值后台摘要、summaryRoom/tail — **已核实**（grep）
14. `reference_project/goose/crates/oi-kit-context-management/src/structured.rs:14-35,120-189,311-326`，`StructuredSummary`、`errors_and_fixes`、`pending_tasks`、normalize/raw-text fallback — **已核实**（grep）
15. `reference_project/oh-my-pi/packages/metaharness/src/compaction/fresh.ts:1-30,110-194`，FreshStart、pointer、transcript 归档、保留尾部 — **已核实**（grep）
16. `reference_project/SWE-agent/sweagent/agent/history_processors.py:85-134`，LastNObservations、原论文保留最近 5 条观察、polling/tag 例外 — **已核实**（grep）
17. `reference_project/gemini-cli/packages/core/src/context/contextCompressionService.ts:108,309-320`，`compressHistory`、functionCall/functionResponse 邻接破坏回退 — **已核实**（grep）
18. `reference_project/ag2/ag2/extensions/compaction_verifier/runner.py`、`report.py`，rollout 边界评分、策略报告、置换 p 值 — **已核实**（grep）
19. The Complexity Trap，arXiv:2508.21433 — **修正**（见文末“修正说明”）
20. Anthropic，*Effective context engineering for AI agents*，`anthropic.com/engineering/effective-context-engineering-for-ai-agents` — **已核实**（含子 Agent 摘要 1,000–2,000 tokens、JIT 检索）
21. Anthropic，*How we built our multi-agent research system*，`anthropic.com/engineering/multi-agent-research-system` — **修正**（标题与 1,000–2,000 tokens 归属）
22. Manus，*Context Engineering for AI Agents: Lessons from Building Manus*，`manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus` — **已核实**（KV-cache、append-only、mask、file-as-context）
23. Cognition，*Don't Build Multi-Agents*，`cognition.ai/blog/dont-build-multi-agents` — **已核实**（部分上下文冲突、共享完整上下文）
24. Context Rot，Chroma technical report — **修正**（8 种输入长度 × 11 个 needle 位置；未发现显著位置效应）
25. Liu et al.，*Lost in the Middle: How Language Models Use Long Contexts*，TACL 2024，arXiv:2307.03172 — **已核实**
26. Wallace et al.，*The Instruction Hierarchy: Training LLMs to Prioritize Privileged Instructions*，arXiv:2404.13208 — **已核实**
27. Debenedetti et al.，*Defeating Prompt Injections by Design*（CaMeL），arXiv:2503.18813 — **已核实**
28. FIDES，*Robust Prompt Injection Defenses using Information-Flow Control*，arXiv:2505.23643 — **修正**（16%/24% 提升针对 OpenAI reasoning 模型；gpt-4o Basic utility 23.6%）
29. Green, Karvounarakis, Tannen，*Provenance Semirings*，PODS 2007 — **修正**（不存在 “trust lattice”；只用 semiring/support sets）
30. Torres-Arias et al.，*in-toto: Providing farm-to-table guarantees for bits and bytes*，USENIX Security 2019 — **已核实**
31. Saltzer, Reed, Clark，*End-to-End Arguments in System Design*，ACM TOCS 1984 — **已核实**
32. Candea, Fox，*Crash-Only Software*，HotOS 2003 — **已核实**
33. Bazel Skyframe，`bazel.build/reference/skyframe` — **已核实**（经 [6] 链接；机制级）
34. Concord，arXiv:2610.05281 — **已核实**（经 [6] 链接；摘要/结论级）
35. *Towards a Science of Scaling Agent Systems*，arXiv:2512.08296 — **修正**（原标题不存在）
36. Yao et al.，*tau-bench: A Benchmark for Tool-Agent-User Interaction in Real-World Domains*，arXiv:2406.12045 — **已核实**（pass^k）
37. Huang et al.，*Large Language Models Cannot Self-Correct Reasoning Yet*，arXiv:2310.01798 — **已核实**
38. Zheng et al.，*Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena*，arXiv:2306.05685 — **已核实**（位置/冗长偏差）
39. Anthropic prompt caching docs，`docs.anthropic.com/en/docs/build-with-claude/prompt-caching` — **已核实**
40. OpenAI API reference，`/responses/compact`（服务端压缩、不透明 item） — **已核实**
41. Anthropic context editing docs，`docs.anthropic.com/en/docs/build-with-claude/context-editing` — **已核实**
42. Kiana V1.1 审计 F-02，见 [7] 评审往来 — **修正**（9 个审计 Agent + 反方复核共 18 个 Agent/0 错误；基线 f902564；F-02 由 59cc644 修复）
43. Packer et al.，*MemGPT: Towards LLMs as Operating Systems*，arXiv:2310.08560 — **已核实**（概念）

### 修正说明

- **[19]** 原引用的“摘要成本 5–7.2%”修正为 0.65–7.2%；“hybrid 优于掩码”不成立；Gemini Flash（thinking 模式）上掩码相对原始上下文为 −4pp。
- **[21]** 标题修正为 *How we built our multi-agent research system*；“子 Agent 返回 1,000–2,000 tokens”属于 [20]，不是 [21]。
- **[24]** 原引用“8 needle depth”修正为 8 种输入长度 × 11 个 needle 位置；未发现显著位置效应。
- **[28]** 16%/24% 的任务完成提升针对 OpenAI reasoning 模型，不是 gpt-4o；gpt-4o 的 Basic utility 为 23.6%。
- **[29]** 不存在 “trust lattice”；本文只用 provenance semiring / support sets。
- **[35]** *Scaling Agent Systems: Architecture, Not Scale* 不存在；真实标题为 *Towards a Science of Scaling Agent Systems*。
- **[42]** 不是“18 个只读审计 Agent”；是 9 个审计 Agent + 反方复核共 18 个 Agent、0 错误；审计基线 f902564；F-02 由 59cc644 修复。
- 历史对话 [7] 中的 ArborMem/AdaCoM/ACE 等数字为评审转述，未在本轮复核，只进下方附录，不支撑决策。

### 未核实（仅备查，不支撑决策）

- [U1] ArborMem，arXiv:2608.17534 — **未核实**（[7] 转述；+5.0pp 与 +3.36–10.31 两处数字不一致）
- [U2] AdaCoM — **未核实**（[7] 转述 32.56→26.44）
- [U3] ACE — **未核实**（[7] 转述 18,282→122 tokens、66.7→57.1）
- [U4] ReSum — **未核实**
- [U5] ACON — **未核实**
- [U6] AgentFold — **未核实**
- [U7] SCH / TVCache / TRACE — **未核实**
- [U8] MCP tool poisoning（Invariant Labs） — **未核实**
- [U9] PoisonedRAG，arXiv:2402.07867 — **未核实**
- [U10] OpenAI Agents SDK Session 自动追加历史 — **未核实**（[7] 转述，未核对 SDK 源码）
