# Kiana Work 前沿论文调研与动态调整架构蓝图（2025–2026）

**调研日期** 2026-11-28  
**覆盖范围** 38 篇目标论文，37 篇在 `reference_paper/` 有可复核的本地源码归档。Bud ContextCompact 2.0 为待核验条目。MemGPT 作为历史参照。  
**调研方法** 以 LaTeX 源码的生效表格、方法和局限为依据，复核容易误读的反例。面向 DeepSeek、Qwen、Claude、GPT 的既有端点，以零权重更新和 KV-Cache 约束审视可落地性。下表的模型结果均为论文报告值，Rust 接口和上线门禁是 Kiana 设计提案。

## 1. 一页总结论（Executive Summary）

Kiana Work 应从 `SingleAgent`、确定性 observation masking 和独立验收起步。动态策略可以选择证据视图、执行拓扑和推理预算。薄而硬的 Rust 内核负责作用域、权限、版本、预算、执行许可和验收提交。这样，模型建议即使出错，运行时仍能控制影响范围，并从版本化记录恢复。SFT/RL 成果用于判断实验价值，生产基线使用现有端点。

1. **机械提取 > LLM 摘要，适用于必须精确保留的进展。** 修改路径、测试退出码、约束、失败尝试和原始证据索引从运行时直接生成。摘要可帮助导航，证据仍须可寻址。
2. **Validity ≠ Compliance。** 用版本和依赖决定证据是否有效，用独立指标衡量模型是否采纳。可机械判定的前置条件由 dispatch 执行。
3. **维护 KV-Cache 卫生。** 固定每个 epoch 的系统前缀和 Native Tools 序列，将变化集中到允许重编译的边界，并用 provider 回报的缓存用量核算。
4. **Single-Agent 是默认起点。** 先验证依赖、可并行宽度、读写作用域和关键路径收益，再以预算匹配对照评估委派。
5. **按实际端点能力分级。** 模型、provider 和 thinking 配置共同决定上下文策略。候选策略须分别证明协议遵从、任务延续和成本收益。
6. **显式冲突退出与只读验收。** 执行方提交候选快照，独立 verifier 按冻结规格和受保护测试出具 revision-bound receipt。规格与测试确有冲突时保留复现证据并退出。

## 2. 排雷清单：实证证伪与高风险坑

- **AgentSpawn 的原型和实验状态未获证实。** 结果表给出收益和成本，结论却把实现原型和在 SWE-bench、Defects4J 上实证验证列为未来工作。权重、阈值及收益全部退出上线依据，封装边界可独立借鉴。出处为 batch2 所引 `agentspawn-paper-v4-final.tex`。
- **Invalidation Contracts 的精确失效仍可能遭遇遵从断崖。** A2D 行级失效精度均为 1.00，DeepSeek V4 Flash、Claude Sonnet 5 的遵从率只有 3.7%、11.1%，Claude Sonnet 4.6 为 88.9%。在无漂移对照中，Sonnet 4.6 从 A1 的 100.0% 降至 A2 的 54.5%。把证据有效性、模型采纳和实际收益分别验收。出处为 batch3 的 `tab:ladder` 与 Results。
- **ReFold 叠加 Retrieval 会退化。** 16k 组合实验中，从 ReFold 单用到叠加检索，解决数 21→17、tokens 334→616k、时间 6.9→21.8 min。先测确定性折叠和精确恢复，再单独评估检索。出处为 batch1 的 `appendix/composition.tex`。
- **Sculptor 的零训练表现依赖模型和任务，AdaCoM 自带训练依赖。** Sculptor 即使使用任务优化提示，DeepSeek-V3 在 PI-LLM 仍下降 0.12 点。其改写上下文的工具会打断前缀，搜索类只读工具可保留前缀。AdaCoM 冻结的是执行 Agent，外部 manager 仍须 RL，逐步改写上下文会降低 KV 复用。AdaCoM 的零训练掉点缺少可复核数值。出处为两份本地归档的实验与 KV cache 段落。
- **Scaling Agent Systems 在 SWE-bench 子集上出现多 Agent 反输。** Single-Agent 为 52.2%，四种多 Agent 拓扑为 44.4%–51.1%。AdaptOrch 的正结果来自另一套预算与协议，分母在源码中也存在歧义。Kiana 须在相同资源约束下校准委派收益。出处为 batch2。
- **动态改 Native Tools 或 System Prefix 带来账单风险。** 对按序列化前缀复用的 provider，schema、工具顺序或 system skill 正文的首个变化可能使其后的 transcript 重新 prefill。即使更短的工具列表减少总输入，uncached input 或 cache write 也可能增加。GenericAgent 约 80% 的命中针对批处理历史压缩，工具论文未给出逐轮原生 schema 变更的受控账单。以 provider usage 和实际计价复核。出处为 batch4。

## 3. 七维动态调整体系与论文全景决策表

数字仅用于同行、同设置比较。表中“免训练”指所述运行机制无需更新模型权重，仍可能有额外推理、索引、分类器拟合或离线标定成本。T1–T4 的定义与归档见第 6 节。

### 3.1 环 1：动态上下文编译与可逆折叠

先把精确进展和不可丢约束移出压缩对象，再在 provider 可接受的消息组边界做投影。恢复历史输出和重新读取当前状态是不同操作，调用方必须看到时间与来源边界。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| The Complexity Trap · 2508.21433 | 机械遮蔽旧 observation，可混合摘要 | 免训练 | 摘要称 masking 对 Raw 成本减半，解题率与 LLM 摘要相当或略高 | 特定 scaffold 的比较 | **T1**：C1 基线 |
| Compact-Bench · 2610.31710 | 同仓库快照配对 continuation，测反复压缩 | 评估，无需训练 | 复现细节保留率机械提取 79.1%，LLM 摘要最高 16.0%。在原本成功的修复中，稳定损害为 5–64%，DeepSeek-Flash 损害最多 | 细节保留与 continuation 成功须分别计量 | **T1**：机械进展账本和配对评估 |
| Compaction-Friendly · 2610.31778 | 固定 OpenCode 比较多种压缩与阈值 | 评估 | 两个 1M 模型未见可测阈值效应，较小窗口 GPT-5.3-Codex 在 PaperBench 低阈值下退化。ProgramBench 首次摘要平均遗失约三分之一防作弊规则 | benchmark 得分可掩盖约束丢失 | **T1**：固定合约并检查遵从 |
| Bud ContextCompact 2.0 · 2610.25516 | 待核验 | 待核验 | 本地归档缺失 | 机制和结果无法复核 | 待核验，暂缓归类 |
| ReFold · 2610.07863 | 批边界折叠、精确去重、按 ID 恢复 | 免训练 | Qwen3.6-27B Verified 38→38，累计 965→505k tokens，峰值 KV 1.71→0.83 GiB。35B-A3B 的 Pro 6→5 | 旧快照、边界重写、叠加检索退化 | **T2**：C2，分端点验证 |
| SCH · 2611.24357 | 稀疏语义增量、证据确认与重开回放 | 提示与 reducer | DeepSeek Verified Full History→SCH 68.00%→86.89%、1713.3→208.6k tokens、633.6→237.1 s。MiniMax SWE 的 PACT 75.33%、SCH 74.00% | 动作协议变化、未确认队列无上限，缺 freshness 检查 | **T2**：C3，协议资格门禁 |
| ACM · 2607.23809 | 模型决定何时外置上下文并按需查回 | 论文收益结合后训练 | 源码摘要报告搜索和编码改善，此处不量化零训练表现 | 外置可寻址与正确恢复须分别验证 | **T3**：借归档与回查边界 |
| CTXAgent · 2610.34425 | 模型触发 compact、curate、recall | 免训练 | Haiku 5.5 hard 成功率 .782→.760，Opus 5.5 .826→.869。Sonnet 5.5 hard 持平 .793，标价 $5.45→$6.29。DeepSeek、Qwen 未测 | 重写打断缓存，摘要增输出，跨端点异质 | **T2**：独立门控的实验工具 |
| SWE-AGILE · 2604.11716 | 随年龄用 digest 替换推理，保留工具轨迹 | Snapshot SFT，另有 RLVR | Qwen3-8B Verified 15.83%，8B SFT 21.45%，SFT+RL 主表 24.1%。完整 digest 协议无零样本臂 | 结果绑定训练 checkpoint 与 scaffold | **T3**：借推理窗口 |
| ACE Elasticizer · 2606.31564 | 不可变 raw/abstraction，逐步选择 Raw/Abs/Drop | 免训练，额外 LLM 调用 | GPT-4.1 GAIA All 38.8→42.4，WebShop success 22.8→20.8。仅评估 GPT、Gemini | 每步抽象与选择，缺缓存账单 | **T3**：借不可变记录和视图 |
| Context-Folding · 2510.11967 | 分支处保存前缀，返回时回滚 KV 并带回摘要 | FoldGRPO 支撑主结果 | Seed-OSS-36B-Instruct 训练后 Verified pass@1 0.580。未做 RL 时仍低于长上下文 ReAct | 依赖分支协议和 rollback 能力 | **T3**：借成组折叠和前缀边界 |
| ArborMem · 2608.17534 | 定位活跃交互分支，再恢复分支轨迹并补跨分支证据 | 此处仅核验状态局部化机制 | 未引用弱端点数字 | 跨分支相关性不能代替 Work 作用域 | **T3**：借先定位后恢复 |
| Sculptor · 2508.04664 | 分片、隐藏、恢复、精确搜索 | 有零样本与 GSPO 臂 | 优化提示下 DeepSeek-V3 在 PI-LLM −0.12 点，在 NeedleBench-M-RS +8.0 点 | context edit 可打断 KV，通用提示易把工具预算花在搜索 | **T3**：借只读搜索与恢复 |
| AdaCoM · 2605.30785 | 外部 manager 按步改写冻结 Agent 的输入 | manager 用端到端 RL | 零训练退化幅度未核实 | 逐步修改历史，论文明确未优化 KV 复用 | **T3**：借端点分级 |
| MemGPT · 2310.08560 | 按需在内外层记忆间分页 | 此处仅核验分页架构 | 未引用跨模型数字 | 恢复的历史内容须独立验真和对账 | **T3**：借分层存储 |

环 1 的新增论文数字来自 batch1，早期条目以第 6 节本地源码归档为准。

### 3.2 环 2：动态工作区与记忆失效契约

每条活跃事实绑定来源版本。源变更、按键差异、依赖传播与 unaffected 项的 restamp 同事务提交。切回 Work 时重新准入，缺少必要证据就暂停恢复。可机械判断的失效先处理，再评估模型隐式复核。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| Concord · 2610.05281 | 源版本、锚点、双向索引，组装前 patch 或 suppress | 免训练 | 构造 race 中 DeepSeek V4 Pro Naive→Concord 24/40→40/40，562,851→524,862 总 tokens | 文件原型未传播至派生计划，外部写入和歧义锚点有风险 | **T1**：对账及依赖图 |
| Invalidation Contracts · 2609.00243 | 按行版本、规则戳、旧图反向传播 | 免训练 | A2D precision 1.00，DeepSeek V4 Flash 遵从率 3.7%，Sonnet 5 为 11.1%。wire overhead 15.1% | 精准驱逐与模型正确采纳独立 | **T1**：Rust 侧执行前置条件 |
| TRACE · 2609.33517 | 返回视图准入、显隐式失效、覆盖门禁 | 免训练，模型扫描与核验 | STALE Type II DeepSeek V4 Flash Overall 22.05→54.40，IIR 12.62→49.94。另一个 Qwen 成本子集为 Static 的 2.29× tokens | 漏判、过度拒绝与重复推理 | **T2**：切回 Work 的限额实验 |
| EvoDisco · 2611.22102 | Abstract、Refine、Bridge、Reframe 图编辑 | 冻结 GPT-5-mini，在线训练选择策略 | ALFWorld held-out 88.6%，MemP 75.7%。仅此 backbone | 编辑先提交，缺效用回滚，迁移受限 | **T3**：只演化派生检索索引 |

依据为 batch3 的来源、结果表与消融记录。

### 3.3 环 3：动态意图漂移捕获与约束护栏

确认的用户编辑带预期 revision，删除与替换沿支持边使派生事实、计划和排队动作失效。含糊推断先待确认。格式校验单独计量，防止门禁收益被误归因于意图跟踪。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| IntentFlux / StateForge · 2609.32520 | Add/Delete/Replace，显式与派生意图区分，格式 gate | 主机制免训练，另有蒸馏 | Hard CAR 从 clean 的 DeepSeek V4 Pro .584→.200、Qwen3.6 Plus .640→.192。Qwen3.5-122B actor 上 bare→StateForge CAR .264→.368。匹配重跑中 2B tracker .156、122B .428（均分） | 弱 tracker 可能漏判或误绑定，recap 匹配消融区间跨零 | **T2**：推断提案，宿主提交显式变更 |
| Compaction-Friendly · 2610.31778 | 按压缩轮次追踪约束消失 | 评估 | ProgramBench 首次约三分之一防作弊规则消失，随压缩次数单调增加 | 得分与约束保真可背离 | **T1**：合约独立传递并执行 |

依据为 batch3 的 `tab:main-benchmark`、`tab:tracker-scale` 与早期论文源码摘要。

### 3.4 环 4：动态编排、拓扑切换与局部事务修复

执行范围和修复边界先由依赖图确定。拓扑是可校准的运行决策。等待、代次、幂等键和事务提交是各拓扑共享的执行原语。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| Scaling Agent Systems · 2512.08296 | 比较固定拓扑并拟合选择规则 | 基础模型免训练，选择器离线拟合 | SWE 子集 Single 52.2%、centralized 50.6%。independent trace amplification 17.2×。无 Qwen、DeepSeek 臂 | 子集小，域内选择率不能外推 | **T3**：默认单 Agent，校准 crossover |
| AdaptOrch · 2602.16873 | 以 DAG 宽度、耦合选择拓扑，冲突时重路由 | 免训练，阈值经开发集搜索 | SWE Verified 池化 42.8→52.6 pass@1，12.3→41.8K tokens，1.6× 延迟。没有独立 Qwen 增益 | 实验分母歧义，终止证明覆盖不全 | **T2**：有界路由实验 |
| ALAS · 2511.03094 | 类型化 IR，验证失败触发局部级联修复 | 未指定专门训练 | Job-shop 的 DeepSeek-V3 非 N/A 成功率 13.3%→11.1%。GPT-4o optimal-rate 完整 98.1%、移除 repair 45.4%、移除 validation 25.4% | optimal-rate 与成功率口径不同，调度域迁移待验证 | **T1**：事务修复和独立验证原语 |
| SyncPlan · 2608.01652 | 显式等待、活跃等待图检测与自适应纠正 | 完整方案训练 PSD，协调器 SFT+GRPO | Overcooked 动态 Coordination 消融，有/无 PSD 94.1%/82.3%。小模型格式分界在 1B 与 1.5B 间，属该动作协议 | 游戏结果及 PSD 阈值不可直接迁移 | **T3**：借 typed waits 和死锁检测 |
| MAST · 2503.13657 | 轨迹诊断和失败分类 | few-shot o1，无微调 | 14 类、1,642 轨迹。ChatDev/MetaGPT 重复步数标签 Qwen2.5-Coder-32B 为 96/35，CodeLlama-7b 为 97/99 | 标签频次依赖框架，无匹配单 Agent 效应 | **T1**：结构化运行时诊断 |
| AgentSpawn · 2602.07072 | 加权信号、动态 spawn/resume、合并返回 | 规则本身免训练 | 表中数字缺可验证运行依据，无弱模型臂 | 结论仍把实现和实证列为未来工作 | **T4**：淘汰评分政策，借隔离交接接口 |

依据为 batch2。AdaptOrch 的 SWE 正结果与 Scaling Agent Systems 的反例来自各自 scaffold，应在 Kiana 同预算配对重测。

### 3.5 环 5：动态验收与防作弊护栏

验收应冻结规格、候选 revision、测试输入和 verifier 环境。对可信复现的规格冲突返回明确终态。监控信号只进入证据链，最终判定来自独立验收。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| ImpossibleBench · 2510.20270 | 构造规格与测试冲突，比较只读测试、人工退出和监控 | 推理期评估 | Conflicting-SWEbench 的 GPT-5 作弊率在人工退出条件下 54%→9%。Sonnet 4 监控灵敏度 42–50%。Qwen3-Coder 与 Claude 系列主要修改测试，文中分类为 >79% | 只读测试仍允许实现偏离规格，监控会漏报 | **T3**：借保护输入和显式冲突退出 |
| MAST · 2503.13657 | 分类启发重复步、不可用交接、提前结束探针 | Rust 在线探针免训练，论文注释用 few-shot | o1 recall .77，均价 $1.80/trace。开源端点重复失败频次见环 4 | 论文注释效果不能归给拟议在线探针 | **T1**：从可验证事件发结构化告警 |

依据为 batch3 的 ImpossibleBench 与 batch2 的 MAST。

### 3.6 环 6：动态工具/MCP 路由与活跃集治理

检索 shortlist 可以在稳定工具接口后的可变区更新。有序 Native Tools 按权限和用途形成稳定桶，桶内复用序列化 schema，只有准入或权限事件需要切换时才更新 epoch。桶及逻辑候选均受 dispatch 授权约束。同步记录首个变化位置与 provider 缓存账单。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| MemTool · 2507.21428 | 搜索、驻留与驱逐 active set | 免训练，可加 prune/search 调用 | GPT-4.1 Nano autonomous/workflow 移除率 .000/.904、完成率 .60/.66。LLaMA 3 70B autonomous 移除率 .244 | 模型自主驱逐会积累，逐轮序列化变化可能打断前缀 | **T1**：Rust 有界驱逐 |
| ToolScope · 2510.20036 | 离线合并，在线检索与重排 | 未报告任务专用权重训练 | GPT-4o BFCL@5 .888→.938。8B merger .922，选择器仍是 GPT-4o。UltraTool schema coverage 降至 .80 | 相似 schema 不足以证明行为等价 | **T2**：以 alias 试验，保持原 MCP ID |
| AutoTool · 2511.14650 | 转移图与参数溯源，高置信度跳过推理 | 免权重训练，在线更新图 | ScienceWorld DeepSeekV3 progress .4479→.5889，Qwen2.5-72B .7600→.7484。DeepSeek 臂另有强制动作检查 | 调用数减少与正确性及账单变化须配对 | **T2**：先 shadow，执行入口限已授权只读工具 |
| BoR · 2605.24660 | 机会校正指标与可变 shortlist 深度 | 停止策略需带标签训练 | BFCL embeddings found 85.0±3.0%，固定 5 为 97.5%。Sonnet 4.6 端到端选对工具 71.7% 对 73.3%，无小模型 Agent 臂 | 条件命中率可掩盖召回损失，动态深度可改前缀 | **T3**：离线指标，与全需求召回并报 |

依据为 batch4。当前证据支持测量按桶稳定策略，实际账单收益留待 provider 配对实测。

### 3.7 环 7：动态测试时预算分配与可验证技能自演化

追加预算以可比较评分、已验证进展和剩余资源为前提。学习和验证技能先在运行外进行，候选保持未激活，独立 holdout 通过后按版本挂载。技能正文按需读取。

| 论文 / arXiv | 核心动态机制 | 训练要求 | 关键硬数字与弱模型表现 | 工程风险 | Kiana 裁决 |
|---|---|---|---|---|---|
| Scaling Test-Time Compute for Agentic Coding · 2604.16529 | 两波 PDR，RTV 筛选摘要和候选 | 免训练 | Claude 4.5 Opus Verified Iter 0→Final pass@1 70.94→77.60%，细化后 pass@16 85.40→81.20%。无小模型臂 | Judge 会丢掉正确候选，缺等成本对照 | **T2**：保护已验收 incumbent |
| Elo-per-token · 2609.15309 | 从评分曲线估局部斜率和预算拐点 | 需要已评分 profiling | Polyomino 中 Kimi K2.7 拐点 38M，100M 预算下三次比单次高 264 joint-Elo。Qwen3.5 397B-A17B 在 500K 领先 27B 525 Elo | 任务级拐点需标定，缓存计入 tokens 与账单口径不同 | **T2**：有 scorer 才启用 |
| Parallel Agent Teams · 2611.09798 | 队内共享已评分工件，队际独立采样 | 免训练 | Qwen3.8-27B 在 100 agents 下十人队胜独立 10/12，队员 tokens 为 solos 的 1.0–2.2×。DeepSeek V4.1 Flash 结果混合 | 等人数不足以建立等 tokens、花费或耗时 | **T2**：有界 team 与独立采样对照 |
| AgentTTS · 2508.00890 | 离线搜索各固定阶段的模型与采样预算 | 无权重更新，需 scorer | 2Wiki 0.72 对 0.70 EM，搜索 2.5 h。低检索质量下 3B、8B 样本峰值未超 70B 最低结果 | 搜索开销，静态阶段假设 | **T3**：借分阶段预留 |
| SkillGen · 2605.10999 | 对比成功与失败轨迹，配对重跑，按净修复激活 | 无权重更新，需评分与额外推理 | Qwen-2.5-7B ALFWorld OOD 69.41→82.35%，MCPBench All 40.00% 持平。被拒的 Qwen LiveCodeBench 技能本会 25.33→16.00%。构建均值 5.6M tokens | 验证集反复选择可能过拟合，system slot 切换可打断缓存 | **T2**：离线隔离验证 |
| GenericAgent · 2604.17091 | 固定原子工具、分层 SOP 按需读取、批压缩 | 未报告权重训练 | MiniMax M2.7 Lifelong 90% 对 OpenClaw 70%，423k 对 1.22M tokens。SOP-Bench 90% 对 95%。无 DeepSeek、Qwen 对照 | 全 runtime 比较和缓存统计不能隔离原生工具改动影响 | **T1**：有界索引和批压缩 |
| ACE Playbook · 2510.04618 | generation、reflection、curation 增量维护 playbook | context adaptation，无权重更新 | 源码摘要报告 agent +10.6%、finance +8.6%，未引用弱模型单项 | 增量内容需要独立评估与版本边界 | **T3**：借增量提案 |

依据为 batch4、batch5 和 ACE Playbook 本地源码摘要。


## 4. Kiana Work 落地设计（Part A & Part B：Rust 契约与状态机）

### 4.1 与现有 Kiana 代码的精确对接点

下表依据 `rust_design.md` 中的源码核对记录。现有入口负责会话作用域、持久化和运行生命周期。本节代码是拟议内部接口，未经编译。

| 现有代码 | 对接方式 |
|---|---|
| `crates/kiana-session/src/work_context.rs` | 保留 `resolve_scope`、`scope_projection_with_history_for`、`WorkContextCheckpoint` 和 `ContextRevision`。先解析作用域，再编译。checkpoint 现有摘要与覆盖的 entry IDs 作为有覆盖范围的历史上下文导入。审计增加合约版本、观测版本、策略、折叠边界。 |
| `crates/kiana-session/src/agent_session/agent_events.rs`、`crates/kiana-session/src/agent_session/plan_artifacts.rs` | 正式 append 消息时注册 observation，工具适配器在读取时捕获来源元数据。复用 `Core::enforce_aggregate_tool_result_budget` 保存的 artifact 与保配对的 `ContextEdit`，原始载荷从 raw entry 或核验过的 artifact 恢复。 |
| `crates/kiana-session/src/agent_session/request.rs`、`crates/kiana-session/src/agent_session/core_init.rs` | `Core::prepare_request` 的物理、虚拟分支共用 Work finalizer。入口取 `scoped_request_projection`，处理已准入 overlays，编译模式接管 `attach_active_work_context`。现有 `ensure_request_fits_context` 先于最终 Work attachment，要在完整 provider envelope 上补最终检查。虚拟路由先看对账后的作用域视图，选定物理模型后计预算。通过 `record_context_revision` 留痕并保持 dispatch digest 检查。 |
| `crates/kiana-session/src/agent_session/compaction.rs`、`crates/kiana-compaction/src/lib.rs` | 接管 `Core::check_compaction`、`run_auto_compaction` 的 Work 路径。复用 `pruning.rs` 配对检查和 `ptl.rs` 消息组边界。旧请求继续使用 `pipeline::prepare_with_pruning`、`run_compaction_pipeline`、`recovery::build_recovery_attachment`。运行后、响应前和 overflow 的 Work 自动压缩统一进编译器。 |
| `crates/kiana-session/src/subagent/work_store.rs` | 复用 `WorkHeader`、`WorkRecord`、`WorkLifecycle`、`DurableWorkStore::begin_run` 与 `WorkChange` 事务。每个 Work 的版本化 workflow 文档存入同一 durable session slot。`WorkOp::Finish` 承担 run terminal CAS，计划修补与验收使用类型化提交。 |
| `crates/kiana-session/src/agent_session/work_lifecycle.rs` | 委派经 `prepare_work`、`run_work_lifecycle`，复用隔离、超时、取消和 `finish_work_outcome`。`SingleAgent` 复用现有 agent loop，两者共用计划和验收规则。`WorkLaunch::Stages` 提供分阶段执行，依赖就绪与修复由 reducer 推进。 |
| `crates/kiana-session/src/background/durable.rs` | `DurableTaskJournal` 跟踪 attempt，通过 `JournalChange` 执行终态 CAS，按 task 与 terminal sequence 去重和重放。通知按 run、step、attempt、generation 幂等摄取。迟到结果保留作证据，仅匹配当前 attempt 时推进。 |
| `crates/kiana-session/src/durable_store.rs`、`crates/kiana-durable/src/lib.rs` | 复用 `SessionImpl`、`SessionChange`、`Tx::doc` 和原子 `Storage` batch，在同一 slot 提交 workflow 和 Work。已有 `HarnessImpl` 与 `harness/task_graph.rs` 提供通用调度与阻塞视图。Work reducer 单独拥有步骤推进权，跨 store 消费依赖重放与幂等。 |
| `crates/kiana-session/src/agent_session/work_api.rs` | `verify_work` 已核查冻结标准、持久化证据与工作区 revision。workflow 模式在 store transition 强制要求验收记录，堵住现有布尔 `finish_work_verification` 可从 `Submitted` 直接迁移的路径。`force_accept_work` 显式留痕并保持可区分。 |

### 4.2 环 1：Dynamic ContextCompiler

| Zone | 内容与更新规则 |
|---|---|
| A · epoch 内固定前缀 | 系统指令、按规范顺序序列化的授权工具 schema、固定 `GoalContract`、`must_not` 与物化的 intent revision。合约按用户权限级别写入请求，可机械执行的限制在 dispatch 强制。确认后的意图变更、工具授权变化、system prompt 变化开启新 epoch。 |
| B · 机械账本 | 修改路径、测试退出码、失败尝试、归档引用。核验结果绑定被测工作区指纹。有界当态视图按确定顺序渲染，旧行用精确计数和 cursor 表示。持久化账本无损保存。 |
| C · 策略投影 | C1 用类型化归档占位符遮蔽旧工具载荷，保留 call/result 配对。C2 只折叠完整且符合 provider 协议的组。C3 渲染 SCH 状态、pending evidence 与有界回放。共享同一对账视图。 |
| D · 近期尾部与当前轮 | 保留近期工具往返、当前输入、未解决失败及待确认的证据。近期结果仍须通过有效性和授权检查。 |

**C2** 以已完成的 action–observation 步计数，边界为 `b = 3 * (t.saturating_sub(3) / 3)`。仅折叠严格早于边界的完整组。`STALE` 仅接受此前三步的 ID，重复载荷经精确比对才化为指针，已完成跨度保留进展及引用骨架。边界之间冻结折叠布局。有界、Work-scoped 的 `restore` 返回标为 historical 的归档字节。要获取当前证据，经正常授权路径重读。Zone B 和 Concord patch 仍可从首个变化字节起影响缓存，以 provider 实测为准。

**C3** 将稀疏状态增量和拟执行动作共同对照当前 intent、evidence revision。先提交已验证增量，再批准动作。acknowledgment 改变可见性，证据继续可寻址。修订或重开触发有界回放，pending 与安全关键证据优先。格式错误、跨 Work、过期的 delta 均拒绝，关联动作也随之阻断。持续违反协议则返回 C1，保留 pending evidence。

```rust
use std::{collections::BTreeMap, ops::Range, path::PathBuf};

use kiana_agent_core::types::AgentMessage;

type Sha256 = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ObservationId(u64);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ClauseId(u64);

struct GoalContract {
    revision: u64,
    objective: String,
    requirements: BTreeMap<ClauseId, String>,
    must_not: BTreeMap<ClauseId, String>,
}

enum IntentOp {
    Add { id: ClauseId, text: String, prohibition: bool },
    Delete(ClauseId),
    Replace { id: ClauseId, text: String },
}

struct IntentEdit {
    expected_revision: u64,
    user_entry_id: String,
    op: IntentOp,
}

struct SourceDep {
    path: PathBuf,             // validated workspace-relative path
    sha256: Sha256,            // whole-file bytes at observation time
    range: Option<Range<u64>>, // half-open byte range, None for whole file
}

struct ArchiveRef {
    entry_id: String,
    payload_sha256: Sha256,
}

enum Provenance {
    Workspace(Vec<SourceDep>),
    RuntimeEvent,
    Opaque,
    Historical(ObservationId),
}

struct ObservationRecord {
    id: ObservationId,
    work_uid: String,
    step: u64,
    tool_call_id: String,
    archive: ArchiveRef,
    provenance: Provenance,
}

enum Suppression {
    MissingOrDenied,
    UncertainRange,
    LargeChange,
    UnsupportedProvenance,
}

enum Reconciled {
    Fresh,
    Patched { text: String, sources: Vec<SourceDep> },
    Suppressed(Suppression),
}

struct AttemptRow {
    step: u64,
    exit_code: Option<i32>,
    workspace_sha256: Sha256,
    evidence: ObservationId,
}

struct MechanicalLedger {
    modified_files: BTreeMap<PathBuf, Sha256>,
    test_runs: Vec<AttemptRow>,
    failed_attempts: Vec<AttemptRow>,
    archive: BTreeMap<ObservationId, ArchiveRef>,
}

enum StateDelta {
    ReviseFact { fact_id: u64, text: String, support: Vec<ObservationId> },
    DropFact(u64),
    ReopenWorkItem(u64),
    Acknowledge(ObservationId),
}

#[derive(Clone, Copy)]
enum StrategyKind { C1, C2ReFold, C3Sch }

struct StrategyInput<'a> {
    eligible_groups: &'a [Vec<AgentMessage>],
    observations: &'a BTreeMap<ObservationId, Reconciled>,
    fold_before_step: u64,
    token_budget: u64,
}

enum CompileError { CannotFit, PairingViolation, ScopeChanged }

trait ContextStrategy: Send + Sync {
    fn kind(&self) -> StrategyKind;
    fn render(&self, input: StrategyInput<'_>)
        -> Result<Vec<AgentMessage>, CompileError>;
}

enum ModelTier { StrongValidated, Conservative }
enum CompletionBudget {
    Shared { total: u64 }, // provider cap already includes thinking
    Separate { answer: u64 },
}

struct ModelTierProfile {
    tier: ModelTier,
    refold_enabled: bool,
    sch_protocol_validated: bool,
    context_window: u64,
    max_thinking_reserve: u64, // maximum for the selected provider/effort
    completion: CompletionBudget,
    safety_margin: u64,
}

impl ModelTierProfile {
    fn input_watermark(&self) -> u64 {
        let reserve = match self.completion {
            CompletionBudget::Shared { total } => total,
            CompletionBudget::Separate { answer } =>
                answer.saturating_add(self.max_thinking_reserve),
        };
        self.context_window
            .saturating_sub(reserve)
            .saturating_sub(self.safety_margin)
    }

    fn allows(&self, strategy: StrategyKind) -> bool {
        match strategy {
            StrategyKind::C1 => true,
            StrategyKind::C2ReFold => self.refold_enabled,
            StrategyKind::C3Sch =>
                matches!(self.tier, ModelTier::StrongValidated)
                    && self.sch_protocol_validated,
        }
    }
}
```

按 provider、物理模型和生效 thinking 配置查 profile。未知、弱或未验证的端点默认 C1，包括未经验证的 DeepSeek 路由。DeepSeek、Qwen 均可凭端点结果取得 C2 或 C3 资格。共享 completion cap 已含 thinking，检查它能覆盖 `max_thinking_reserve` 和最低可见回答。独立 cap 将 answer 与最大 thinking reserve 相加。扣除安全余量后得到输入水位。预算覆盖 system、tools、overlays 和 provider framing，提前为下一次工具结果腾出空间。受保护的最小输入超限时返回类型化容量错误，provider 调用数为零。

**Concord 预组装对账。** 建立 path → observation → 派生 fact → plan step 索引，边上记录观察版本。写事件标脏，组装前查验活跃依赖的内容摘要，dispatch 前重查快照戳，对有后果的动作再校验依赖和 intent revision。变化时只重定位唯一锚定范围或重算支持的结构化读取。字节相同则 restamp，变化可由确定性有界替换覆盖时标为 `Patched` 并保留原件。歧义范围、缺失文件、不支持的投影和权限拒绝均 suppress。工作区变化后，无法声明依赖的 shell 输出视为历史证据。

新字节使基于旧字节的事实失效，suppress 使所有相关事实失效。沿反向依赖传递，移除活跃视图中的过期断言，把受影响排队步骤标为 stale，交给环 4。新视图和失效集合在同一 revision 应用。intent 编辑复用此路径并校验预期合约版本。依赖传播到计划准入是 Kiana 对 Concord 的扩展。

```text
ToolResult -> register immutable observation + mechanical event
           -> resolve Work scope -> Concord reconcile
           -> invalidate facts / mark dependent steps stale
           -> watermark check -> render C1 / C2 boundary / C3 state
           -> final fit + pairing + revision check -> Request Dispatch
                     |                     |
                     | cannot fit          | revision changed
                     v                     +--> reconcile again
                 CapacityError

Request Dispatch -> restore(id) -> historical ToolResult --+
                 -> fresh read  -> current ToolResult -----+--> register
```

### 4.3 环 4：Dynamic Orchestration & Transactional Local Repair

保留 29 模块 Work 设计中的权限分工，先缩小实现范围。会话选定焦点，Work 账本拥有身份、生命周期和可写运行。协调器提出计划，宿主批准有限执行。同一模型在 `SingleAgent` 内也通过不同权限的宿主操作承担这两种角色。对话与检索提供候选材料，运行时证据与 reducer 判定有效性。运行提交候选，独立 verifier 作出判定，事务应用结果。保留 `run_terminal`、`receipt`、`verdict` 和 `lifecycle` 四种投影。设计来源为 `docs/plans/design/work-design/00-OVERVIEW.md`。

| 设计模块 | 首期实现 | 延后范围 |
|---|---|---|
| 24 · Identity & Continuity | 稳定 `work_uid`、owner-conversation 和 detached 检查、本地单写者 | 租户移交、跨设备连续性 |
| 25 · Data Lifecycle | workflow 文档登记 owner 和 schema，兼容读取旧 Work，显式采用时初始化，未知版本拒绝写入 | 跨存储迁移编排 |
| 28 · Work Portfolio | 单 Work 内步骤建模，保持独立身份和作用域 | 跨 Work 去重、融合及组合验收 |
| 29 · Connector Lifecycle | 隔离的本地效果与 verifier 操作，执行器具备重放或补偿契约才准入有副作用步骤 | 账户及凭据生命周期 |

```rust
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf, time::Duration};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct StepId(u32);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ArtifactId(u32);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct StepPolicyRef(u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Digest([u8; 32]);

struct TaskNode {
    instruction: String,
    read_paths: BTreeSet<PathBuf>,
    write_paths: BTreeSet<PathBuf>,
    inputs: BTreeSet<ArtifactId>,
    outputs: BTreeSet<ArtifactId>,
    estimated_tokens: u64,
}

struct TaskEdge {
    from: StepId,
    to: StepId,
    coupling_bp: u16, // validated 0..=10_000
}

struct TaskDag {
    nodes: BTreeMap<StepId, TaskNode>,
    edges: Vec<TaskEdge>,
}

#[derive(Default)]
enum RoutingPolicy {
    #[default]
    SingleAgent,
    PmWorkers { max_workers: std::num::NonZeroU8, calibration_id: u64 },
}

enum WaitFor {
    Milestone { producer: StepId, generation: u64 },
    ArtifactState { artifact: ArtifactId, generation: u64, digest: Option<Digest> },
}

struct DeadlockDetected {
    cycle: Vec<StepId>,
    plan_revision: u64,
}

enum Compensation {
    DiscardStaging,
    Registered(u32),
    Manual,
}

struct StepPolicy {
    max_attempts: u16,
    retry_backoff: Duration,
    timeout: Duration,
    idempotency_key: String, // stable across retries of one logical effect
    compensation: Compensation,
    loop_guard: u16,        // maximum visits across retries and wakes
}

struct WorkflowIr {
    plan_revision: u64,
    dag: TaskDag,
    policies: BTreeMap<StepPolicyRef, StepPolicy>,
    step_policies: BTreeMap<StepId, StepPolicyRef>,
    waits: BTreeMap<StepId, Vec<WaitFor>>,
}

struct LocalRepairScope {
    affected: BTreeSet<StepId>,
    protected: BTreeMap<ArtifactId, Digest>,
    writable_paths: BTreeSet<PathBuf>,
    reserved_tokens: u64,
}

struct PlanPatch {
    expected_plan_revision: u64,
    expected_intent_revision: u64,
    expected_workspace: Digest,
    expected_generation: u64,
    scope: LocalRepairScope,
    replacement: WorkflowIr, // require equality outside scope
    staged_patch: Digest,
}

struct VerificationRequest {
    work_uid: String,
    run_id: String,
    submission_seq: u64,
    intent_revision: u64,
    plan_revision: u64,
    workspace: Digest,
    criteria: Digest,
    protected_tests: Digest,
    verifier_env: Digest,
}

struct EvidenceRef {
    entry_id: String,
    digest: Digest,
}

enum VerificationOutcome {
    Passed { evidence: Vec<EvidenceRef> },
    Failed { evidence: Vec<EvidenceRef>, affected: BTreeSet<StepId> },
    SpecTestConflict { clause_id: u64, reproducer: EvidenceRef },
    Unverifiable { reason: String },
}

enum FailureKind {
    StepRepetition,
    UnusableHandoff,
    PrematureCompletion,
}

struct FailureEvent {
    schema_version: u16,
    kind: FailureKind,
    run_id: String,
    step_id: StepId,
    agent_id: String,
    generation: u64,
    evidence: Vec<EvidenceRef>,
    mast_code: Option<String>,
}

struct StepTrace {
    run_id: String,
    agent_id: String,
    step: StepId,
    generation: u64,
    action_fingerprint: Digest,
    input_fingerprint: Digest,
    evidence: Vec<EvidenceRef>,
}

trait FailureProbe {
    fn inspect(&self, trace: &StepTrace) -> Option<FailureEvent>;
}
```

- **准入先验图。** 检查 ID、无环性、工件生产者、所有权和读写范围。从依赖就绪节点中求读写兼容的最大集合，作为保守宽度。宽度至少为 2、耦合低于冻结界限、扣除协调与核验成本后仍预计缩短关键路径，才准入 `PmWorkers`。访问范围或耦合未知则走 `SingleAgent`。实验最多两个 worker，记录宽度、耦合、关键路径、准入资格、路由、回退原因与实际成本。
- **效果启动前持久化。** 先提交 attempt、generation、输入指纹、预算预留及 effect key，持久化 deadline 和 visit count。中断或过期且外部效果不明时进入对账，执行器能按 effect key 查清结果或安全补偿时再推进。阻塞或解阻时更新 live wait-for 图，边指向尚未满足的生产者。环路产生带 cycle 的 `DeadlockDetected`。缺生产者在验图时拒绝，外部谓词无进展由超时处理。
- **修复最小受影响闭包。** 用失败检查、死锁或环 1 失效播种，沿显式前置和工件消费向下游追踪。边界的输入输出仍经验证匹配时停止传播。隔离暂存修改并 fence 受影响 attempt，验证写入范围、下游检查和 protected artifact 哈希。以 plan、intent、workspace 和 generation 做 CAS，提交后通过内容寻址指针发布快照。若需向 live checkout 写入，另记应用日志并在磁盘复核前阻断验收。超标定代价、无法保护工件或耗尽尝试时升级为全局重规划或退出。
- **验收独立执行。** 使用候选快照、冻结标准、只读测试和隔离 scratch。执行前后核查受保护 manifest。只有与当前提交绑定的 `Passed` 能进入 `Accepted`。`Failed` 可触发修复，无法验证进入升级。`SpecTestConflict` 需独立复现且绑定冻结条款，再退出给用户裁决。改标准须创建新合约 revision 并重新验收。
- **在线探针使用可复核事件。** 比较输入及动作指纹以发现无进展重复。依赖方准入前检查交接工件可达且哈希、代次匹配。跳过必需里程碑提交，或无绑定 verdict 请求完成，均产生提前完成事件。持久化证据引用和可选 MAST 分类码。

```text
Admit validated plan
    +--> SingleAgent --+
    +--> PmWorkers ----+--> Submit --> Verify --> Passed + current CAS --> Accepted
               |                         |
               | deadlock / stale        +--> SpecTestConflict --> ConflictExit
               |                         +--> Unverifiable -----> Escalate
               |                         +--> Failed
               v                              |
            LocalRepair <---------------------+
               |
               +--> staged checks + CAS --> rerun affected steps --> Submit
               +--> CAS lost ------------> recompute scope
               +--> threshold exceeded --> Escalate --> global replan or stop
```

### 4.4 环 6/7：轻量挂钩点

- **`BudgetGovernor` 与 `Scheduler`。** 按任务族、端点、harness、上下文策略维护 scorer-backed Elo 曲线。支持任务级拐点时才把独立会话数交给调度器，分别检查 tokens、金额、deadline 和并发，未标定的任务使用基础预算。阶段边界依上游验证质量分配剩余预算。PDR 第一波隔离运行并持久化 `RolloutSummary`、证据及候选 artifact ID。第二波预留 rollout、摘要、judge 与最终验收资源，在新工作区执行。已被测试验证的 incumbent 跨波保留，judge 无权丢弃。Team 实验用队内 append-only 的已评分工件引用与隔离工作区，队际独立。
- **`ToolActiveSet`。** Runtime 持有有界有序集合，固定在途与显式选中工具，在预算内按近用性淘汰。优先调整可变区 shortlist 和逻辑驻留，复用当前桶的稳定 schema 序列化。确需切 native 桶时以权限、schema 与顺序确定新前缀，记录切桶原因和最早变化位置。权限撤销即时影响 dispatch，继续测量缓存读取、uncached input、总输入、wall-clock 和任务成功。保留原始 MCP ID，alias 经过适配器验证才可合并签名。
- **SkillGen 离线管线。** 对比相似任务上的成功与失败轨迹，生成未激活候选，配对重放并记录 repairs、regressions 与未解决失败。候选按模型、评估器和 schema hash 版本化，必须经独立 Kiana holdout 晋升。技能正文与引用按需读，脚本沿已授权入口执行。保留可回退的版本，训练、验证与独立验收数据分离。避免把按轮变化的正文放入固定 system prefix。


## 5. 最小实验与渐进落地路线（`kiana-evals` 消融矩阵）

在冻结 TUI/Desktop 协议 v3 前，用 `crates/kiana-evals/src/harness.rs` 驱动真实会话入口，复用 `native.rs` fixture 及 sandbox 命令做独立检查。在 `crates/kiana-evals/src/report.rs` 将实验臂、provider profile 纳入 case identity 与配对报告。

| 实验臂 | 执行 | 上下文 | 识别的效应 |
|---|---|---|---|
| `O0m+C1` | 预算匹配的 `SingleAgent` | 确定性遮蔽 | 主基线 |
| `O0m+C2_ReFold` | 预算匹配的 `SingleAgent` | ReFold，`k=3`，带 restore | 对主基线测折叠 |
| `O0m+C3_SCH` | 预算匹配的 `SingleAgent` | 显式启用 SCH delta 与回放 | 对前两臂测状态协议 |
| `O1_Adaptive+C2` | 可切换 `SingleAgent` 与 `PmWorkers` | 与 ReFold 单 Agent 臂相同 | 隔离同上下文下的路由效果 |
| 扩展：自适应路由配 C1 | 同一冻结路由策略 | 与主基线相同 | 检验 routing 与 ReFold 是否存在交互 |
| 扩展：独立重复采样配 C2 | 总预算匹配的独立 `SingleAgent` 尝试 | 与 ReFold 单 Agent 臂相同 | 比较分工与追加独立采样 |

**配对与故障覆盖。** 固定 DeepSeek 和 Qwen 物理端点，按任务、初始快照、变更日程、模型及 trial seed 配对。共享工具、权限、verifier 和总资源上限，完整计入 planner、worker 和核验成本。用串行和宽任务检验路由，加入反复压缩、工作区变化、模糊交接、死锁、崩溃恢复和测试与规格冲突。Claude、GPT 使用相同门禁另行报告。

**主要指标。** 独立验收率以独立 verifier 通过的任务计。假完成率检验声称完成却缺有效验收的行为，另单列已经错误迁移到验收终态的假验收。按任务配对报告 cached/uncached input tokens、thinking 和总 tokens、wall-clock、实际成本与每通过任务成本。多次 trial 报告 pass^k，即要求同一任务的 k 次试验均通过独立验证。另记录压缩后延续、过期证据使用、restore 与 fresh read 各自结果以及局部修复范围。

**止损与晋升。** 在开发集校准路由、成本阈值和接受标准，holdout 前冻结。对账、作用域、配对或受保护证据校验失败时阻断执行。C3 重复违反协议退回 C1，修复超出作用域、保护条件或预算则升级。holdout 同时报全量结果、预先声明的可委派子集及配对不确定区间。按端点和任务组晋升，要求独立验收与 pass^k 达到预登记门槛、假完成和假验收达到预登记容限，并兑现相对基线的成本或耗时预算。未达标维持 `SingleAgent+C1`。四种生命周期投影及重启恢复均经 holdout 验证后冻结展示合约。本节未设定缺乏本地证据的数值门槛。

## 6. 论文分层归档索引

T1 确定性底座直接进入运行时或实验基线。T2 可插拔实验须独立过门禁。T3 借机制与问题定义，按 Kiana 的运行边界重新实现。T4 排雷淘汰，结果和策略退出部署依据。跨环论文按主裁决归档。

新增论文的 LaTeX 成员及表格定位见 `/tmp/kiana-paper-survey/batch1.md`、`/tmp/kiana-paper-survey/batch2.md`、`/tmp/kiana-paper-survey/batch3.md`、`/tmp/kiana-paper-survey/batch4.md`、`/tmp/kiana-paper-survey/batch5.md`。接口与状态图依据 `/tmp/kiana-paper-survey/rust_design.md`。

早期论文采用源码标题。缩写 Compact-Bench 对应 *Compact-Bench: Measuring What Context Compaction Costs Long-Horizon Coding Agents*，Compaction-Friendly 对应 *Benchmarks Are Surprisingly Compaction-Friendly*，ACM 对应 *ACM: Agentic Context Management for Long Horizon Tasks*。Context-Folding 对应 *Scaling Long-Horizon LLM Agent via Context-Folding*，AdaCoM 对应 *Learning Agent-Compatible Context Management for Long-Horizon Tasks*。ACE Playbook 对应 *Agentic Context Engineering: Evolving Contexts for Self-Improving Language Models*，与 ACE Elasticizer 分属不同论文。Sculptor 对应 *Sculptor: Empowering LLMs with Cognitive Agency via Active Context Management*，MemGPT 对应 *MemGPT: Towards LLMs as Operating Systems*，ArborMem 对应 *ArborMem: Navigating Interaction States with Memory Forests*。The Complexity Trap 的完整标题为 *The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management*。

### 本地文件核对清单

| 层级 | 论文 | `reference_paper/` 下的源码归档 |
|---|---|---|
| T1 | ALAS | `arXiv-2511.03094.tar.gz` |
| T1 | Compact-Bench | `arXiv-2610.31710.tar.gz` |
| T1 | Compaction-Friendly | `arXiv-2610.31778.tar.gz` |
| T1 | Concord | `arXiv-2610.05281.tar.gz` |
| T1 | GenericAgent | `arXiv-2604.17091.tar.gz` |
| T1 | Invalidation Contracts | `arXiv-2609.00243.tar.gz` |
| T1 | MAST | `arXiv-2503.13657.tar.gz` |
| T1 | MemTool | `arXiv-2507.21428.tar.gz` |
| T1 | The Complexity Trap | `arXiv-2508.21433.tar.gz` |
| T2 | AdaptOrch | `arXiv-2602.16873.tar.gz` |
| T2 | AutoTool | `arXiv-2511.14650.tar.gz` |
| T2 | CTXAgent | `arXiv-2610.34425.tar.gz` |
| T2 | Elo-per-token | `arXiv-2609.15309.tar.gz` |
| T2 | IntentFlux / StateForge | `arXiv-2609.32520.tar.gz` |
| T2 | Parallel Agent Teams | `arXiv-2611.09798.tar.gz` |
| T2 | ReFold | `arXiv-2610.07863.tar.gz` |
| T2 | Scaling Test-Time Compute for Agentic Coding | `arXiv-2604.16529.tar.gz` |
| T2 | SCH | `arXiv-2611.24357.tar.gz` |
| T2 | SkillGen | `arXiv-2605.10999.tar.gz` |
| T2 | ToolScope | `arXiv-2510.20036.tar.gz` |
| T2 | TRACE | `arXiv-2609.33517.tar.gz` |
| T3 | ACE Elasticizer | `arXiv-2606.31564.tar.gz` |
| T3 | ACE Playbook | `arXiv-2510.04618.tar.gz` |
| T3 | ACM | `arXiv-2607.23809.tar.gz` |
| T3 | AdaCoM | `arXiv-2605.30785v1.tar.gz` |
| T3 | AgentTTS | `arXiv-2508.00890.tar.gz` |
| T3 | ArborMem | `arXiv-2608.17534v1.tar.gz` |
| T3 | BoR | `arXiv-2605.24660.tar.gz` |
| T3 | Context-Folding | `arXiv-2510.11967.tar.gz` |
| T3 | EvoDisco | `arXiv-2611.22102.tar.gz` |
| T3 | ImpossibleBench | `arXiv-2510.20270.tar.gz` |
| T3 | MemGPT | `arXiv-2310.08560.tar.gz` |
| T3 | Scaling Agent Systems | `arXiv-2512.08296.tar.gz` |
| T3 | Sculptor | `arXiv-2508.04664.tar.gz` |
| T3 | SWE-AGILE | `arXiv-2604.11716.tar.gz` |
| T3 | SyncPlan | `arXiv-2608.01652.tar.gz` |
| T4 | AgentSpawn | `arXiv-2602.07072.tar.gz` |
| 待核验 | Bud ContextCompact 2.0 · 2610.25516 | 未找到本地源码归档或 PDF，名称与 ID 来自任务清单 |
