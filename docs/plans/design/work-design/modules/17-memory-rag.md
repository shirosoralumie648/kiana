# 17 记忆积累与检索候选（Memory & RAG）

> 本文只定义一个模块：长期记忆的积累、分层、抽取、合并、失效、删除与“检索候选 + 准入”。它不定义 Work 事实是否对当前版本有效，也不定义是否行动、是否完成、当前上下文如何拼装。凡与这些判断冲突的地方，本模块一律让位（见 §与其他模块的接口）。
>
> 现状基线：`crates/kiana-memory` 已有文件式记忆、写入 gate、脱敏、审计、tombstone、冻结快照与 side-query 召回；`crates/kiana-session` 已有每轮 `<memory-context>` 注入与压缩后刷新。本文的差距表逐条给出文件与行号。

## 职责与边界

### 本模块负责

1. **长期记忆分层**：原始事件引用（L0）、Work 工作记忆边界（L1，不归本模块持久化）、情节记忆（L2）、语义记忆与概念节点（L3）、程序/技能记忆（L4）。
2. **适用范围与失效标记**：每条记忆带 scope、applies_to（Work/仓库/分支/提交区间/路径/符号/环境/配置摘要）、双时间（事件时间与记录时间）、状态（Current/Historical/Unknown/Quarantined）、superseded_by 与冲突组。
3. **抽取、合并、去重、遗忘、GC**：模型只提案，系统做确定性合并、预算控制、tombstone 与删除传播。
4. **跨 Work 经验记忆**：默认隔离；只有显式 grant 的、经验收的 Work 经验可以共享，且永不共享原始事件与 Work 私有状态。
5. **检索候选**：输出带来源、时间、适用版本、信任、置信度、覆盖报告的 `MemoryCandidate`。
6. **准入判定**：按角色、Work、版本、权限、时间、来源做资格判定，而不是相似度 top-k；缺失字段 fail-closed。
7. **防投毒与跨 Work 污染**：quarantine、trust tier、独立佐证、strict 扫描、异常检索检测、跨 Work 红线。
8. **用户可见与删除**：列出、解释、纠正、抑制、遗忘、导出；删除沿 `used_event_ids` 传播到条目、摘要块、概念节点与共享副本，直到不动点。

### 本模块不负责（硬边界）

| 不负责的事 | 归属 | 本模块只做什么 |
|---|---|---|
| 候选对当前代码/版本是否有效 | `fact-version-graph` / PM | 提供 `applies_to`、version anchor、status；不裁决版本真相 |
| 是否行动、派工、重规划 | `pm-orchestrator` | 提供候选与覆盖报告；不把候选塞进任务包 |
| 完成判定、验收 | `acceptance-gate` | 记忆永远不是完成证据；验收通过后才可写情节记忆 |
| 当前上下文拼装、预算分配 | `context-compiler` / `budget-governor` | 只给候选与 token 估算；不直接写消息、不写 system |
| 事实账本与证据库 | `fact-version-graph` / `receipt-evidence` | 只读版本集合与失效事件；候选必须绑定证据 id，不能写证据库 |
| 原始事件存储 | Session/Event 层 | 只存 event_id 与 span，不复制 transcript |
| Work 工作记忆/checkpoint | `work-context` / `context-compiler` | 不把 L1 当长期记忆；只有显式晋升才进入 L2 |

### 模块不变量（可测试）

- **M1 候选不等于事实**：本模块的任何输出都不能直接成为 Work fact 或验收证据；进入事实必须经 `fact-version-graph` 与用户/verifier 晋升。
- **M2 不进入 system**：记忆内容永不写入 system prompt、system 段或工具定义；只在带 nonce 的 user-data 块中出现。
- **M3 删除闭包**：删除源事件或条目后，所有 `used_event_ids`/`derived_from` 可达的条目、摘要块、概念、共享副本在一个维护周期内失效；tombstone 可重放。
- **M4 跨 Work 默认隔离**：没有显式 grant，任何 Work 经验不会被另一个 Work 召回；未知 Work 路由返回 `NeedsClarification`，不回退全局相似度。
- **M5 当前证据优先**：记忆注入不得占用为当前证据保留的硬性下限；预算不足时先丢记忆，不丢当前证据。
- **M6 用户可纠正**：用户对记忆的纠正、抑制、删除是最高优先级来源；不得被后续抽取静默覆盖。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的

| # | 想法 | 出处 | 在本模块的落点 |
|---|---|---|---|
| U1 | “Memory 负责积累，RAG 负责找候选；Work 回答我们现在在做哪件事、哪些事实对这个版本仍有效、谁能行动、怎么才能宣布完成。” | `Kiana_Work_设计想法总览.md:44` | 全文边界；D2、D5、D6、D9 |
| U2 | 对话体验不变，内部围绕 Work 动态组装上下文；不是给检索加任务标签。 | 同上 `:14`、`:44` | D1 分层、D9 Work 命名空间、D10 注入位置 |
| U3 | 事实要带版本、按依赖失效；Git 锚定提交态，未提交改动/新文件/配置/环境也算；事实三态当前/历史/未知。 | 同上 `:49` | D3 双时间/applies_to、D6 与事实账本的关系、D5 的 version anchor |
| U4 | 外部或代码中的文本是数据，不因进入上下文就升级成系统指令。 | 同上 `:42` | D2 候选不进 system、D11 渲染隔离 |
| U5 | 用同一 DeepSeek 做三臂评测：单 agent / PM+单 Worker / PM+按需并行；看独立验收率、误判完成率、token、耗时。 | 同上 `:27` 及对话记录 | D13 评测设计；记忆致错作为独立指标 |

### 调研新增的（用户未指定，本文拍板）

| # | 扩展 | 为什么需要 | 落点 |
|---|---|---|---|
| R1 | L0–L4 五层与所有权划分 | 用户只说了“积累/候选”，没说工作记忆与长期记忆的边界；不分层会把 Work 临时状态当长期记忆 | D1 |
| R2 | v2 schema：scope/applies_to/双时间/receipts/trust/confidence/status | 现状字段不足以做 Work/版本/权限准入 | D3 |
| R3 | A/T/U/P 资格判定 + coverage + fail-closed | “不只相似度”需要可执行的四门与拒绝理由 | D5 |
| R4 | quarantine、trust tier、独立佐证、strict 扫描 | 投毒与“模型自写记忆”风险；用户只提了“不能污染判断” | D4、D11 |
| R5 | 删除不动点、tombstone v2、used_event_ids | 用户问“删除如何传播到摘要/事实”，但未给机制 | D8 |
| R6 | 跨 Work 共享 grant 与硬红线 | 用户问“哪些内容绝不能被其它 Work 检索到” | D9 |
| R7 | 注入预算与当前证据硬下限 | 用户问“如何避免挤掉当前关键证据” | D10 |
| R8 | 确定性增量合并、防 context collapse、summary 可重建 | 现状 `memory_summary.md` 由模型整段重写，风险高 | D7 |
| R9 | 审批/可见/纠正 UX 与审计 | 用户问“用户如何查看、纠正、删除” | D12 |
| R10 | 模块 KPI：准入精度、覆盖、stale 注入率、跨 Work 泄漏率、删除闭包率、记忆致错 | recall@k 不能代表模块价值 | D13 |

### 用户未指定、本文明确拍板的边界

- 谁批准：用户显式写入即时生效；后台抽取默认只进 quarantine，不自动召回；低风险自动晋升默认关闭（D4）。
- 何时晋升为“事实”：不由本模块决定；本模块最多把候选交给 `fact-version-graph`/PM，由其按版本与证据裁决（D2、D6）。
- 删除传播：本模块负责记忆侧闭包；事实侧由 fact ledger 按自己的依赖失效规则处理，本模块只上报受影响的 fact/candidate id（D8）。
- 跨 Work：默认全隔离；共享必须显式 grant、可撤销、带 TTL；原始事件永不共享（D9）。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处（对 Kiana） |
|---|---|---|---|
| Claude Code memdir | 四类记忆（user/feedback/project/reference），准入标准是“无法从当前工程状态推导”；feedback/project 强制 `rule/fact + Why + How to apply`；私有 feedback 写入前检查团队冲突 [3] | “不可推导才入记忆”、Why/How、相对日期转绝对日期 | 只有 user/project 两个 scope，没有 Work/版本；不能直接满足“候选对当前版本是否有效” [3] |
| Claude Code 召回 | side query 在清单上选 ≤5 条，排除已加载的 MEMORY.md 与前几轮已展示路径；刚用过的工具文档负过滤，但 warnings/gotchas 豁免 [4] | 已注入去重、工具负过滤、警告豁免 | 仍是会话级，不是 Work 级；没有版本/权限/来源准入 [4] |
| Codex memories | Phase 1 按 rollout 抽 raw_memory+summary；Phase 2 单锁全局整合，`max_unused_days` + usage_count 排序；`applies_to: cwd=...; reuse_rule=...`；遗忘由输入 git diff 驱动；召回强制 `<citation_entries>` path:start-end 与 rollout_ids [5][6] | 两层结构、applies_to/reuse_rule、输入驱动遗忘、结构化引用、rollout 证据 | applies_to 只有 cwd，没有分支/提交/依赖版本；全局单锁整合不适合多 Work 并发；仍假设一个全局记忆库 [5][6] |
| Graphiti / Zep | 四时间戳 `valid_at/invalid_at/expired_at/reference_time`；矛盾才关闭区间，进度/活动不算矛盾；episode 非有损、双向 provenance [7][8][26] | 双时间、矛盾门控、失效保留历史、episode 与语义分层 | 假设自己的图是真相源；Kiana 的权威是 fact ledger；Zep 的抽取在 knowledge-update/assistant 类别有回退（76.9→74.4、81.8→75.0）[26] |
| Mem0 v3 | 单趟 ADD-only，不覆盖不删除，冲突事实并存并附时间；混合检索（语义/关键词/实体）+ 时间排序；LoCoMo 71.4→91.6、LongMemEval 67.8→93.4；抽取 p50 约 2.0→1.0s [9] | 写入端不做 LLM 冲突裁决；宽召回窄注入；时间作为独立召回臂 | 产品口径是单用户/会话，没有 Work/角色/版本准入；ADD-only 需要配套 GC 与冲突 UI [9] |
| Mem0 论文 | ADD/UPDATE/DELETE/NOOP 工具调用；Mem0g 冲突关系标 invalid 不物理删；LOCOMO 66.88/68.44 vs full-context 72.90；memory tokens 1,764/3,616 vs 26,031 [29] | 显式 op、可审计、可回滚；压缩记忆的成本优势 | 完整上下文质量仍最高；DELETE 不能由模型自由执行；Kiana 不能让记忆替代当前证据 [29] |
| Cognee | 冲突审议 `resolve_conflict` 保留被拒事实（current/superseded）；session invalidation 按 `used_graph_element_ids` 传播到不动点；按数据项追加 tombstone，最后写 [10][12][13] | 冲突保留、删除不动点、tombstone 账本、数据集鉴权 | 只在自身图内审议；没有“记忆 vs 外部事实账本”的仲裁；Kiana 必须让 fact ledger 优先 [10][12][13] |
| Letta memory blocks | 常驻上下文块、always visible、默认读写、整块替换、last-write-wins；块可跨 agent 共享 [22] | “不变式/偏好”与检索记忆分开；只读块 | 常驻块破坏 prompt cache、跨 Work 泄漏、并发 last-write-wins；Kiana 不采用常驻可写记忆 [22] |
| ChatGPT Memory | saved memories 与 chat-history reference 分轨；删除源会话不自动删除 saved memory；Settings 可看来源并纠正/删除；“Don't mention”只抑制；project-only memory 禁止跨项目；关闭 reference 后计划 30 天内移除派生上下文 [21] | 显式记忆/派生摘要/抑制三态、来源可见、project-only 等价开关 | 没有 Work/版本；删除不传播到已存记忆；30 天是产品承诺，不是可验证闭包 [21] |
| Cursor Memories | 后台生成的记忆引入用户审批（1.2 GA）[24] | “后台生成 → 审批 → 可召回”状态机 | 只解决审批，不解决版本/Work/删除传播；另有 2.x 移除 memories 的第三方说法，未核实，不采用 [24] |
| Hermes Agent | strict 扫描用于记忆/技能写入且直接阻断（send_to_url、authorized_keys、改 CLAUDE.md/CI/配置、硬编码密钥）；渲染快照脱敏但磁盘保留原文；冻结快照不改提示词；审批 pin 整条字节 [15][16] | 写时 strict BLOCK、渲染与存储分离、不截断、冻结快照、TOCTOU pin | 规则是启发式，不是完整防投毒；Kiana 需要再加 quarantine/佐证/跨 Work 隔离 [15][16] |
| Hindsight | 四路召回（语义/BM25/图激活/时间图）→ RRF → cross-encoder → MMR → token 预算；tags/时间窗/min_score 元数据过滤；预算自适应 [17] | 多臂召回、先元数据过滤再排序、预算按上下文比例 | 没有为“当前证据”留硬性下限；没有 Work/角色准入；Kiana 只取机制，不照搬其单库假设 [17] |
| LangMem | 默认 enable_deletes=False；提示 enrich/prune/organize，错误/过时用 update 修正；一次并行多工具更新 [18] | 抽取只做增量、默认不删、批量提交 | 仍是单记忆库；没有 Work/版本；Kiana 需要更强删除语义与审计 [18] |
| Mastra | 观测记忆默认 thread scope；resource（跨线程共享）已弃用，因为 prompt caching 与效果更差；工作记忆也分 thread/resource [19] | 跨 Work 经验不合并进常驻提示词，只作检索候选；每 Work 局部工作记忆 | 只是产品经验，不是准入/删除机制；Kiana 用其结论支持 D1/D9 [19] |
| Agent Zero | 按子目录/profile 作用域；load/save/delete/forget 四个动作各自鉴权；删除支持 cascade；召回结果按原 scope 一次性消费 [23] | 读/写/删/遗忘分权；跨 Work 候选带原 scope 且一次性消费 | 没有版本/时间；没有事实账本；Kiana 需要更细的角色矩阵 [23] |
| AgentScope ReMe | 每轮回复后自动写回，智能体没有手动写记忆工具；按 session 隔离；后台 dream consolidation；检索结果作为 “Relevant memories” 注入 [20] | 自动写回+后台整合可作为对照；session 隔离 | 反例：不可信内容直接入库、无审批点；Kiana 默认不采用全自动写回 [20] |
| AI 论文中的系统（ArborMem/TRACE 等） | 见 §研究证据 | 分支本地化、A/T/U/P、coverage、fail-closed、revision | 多为预印本或非编码场景；不能直接外推为 Kiana 的产品结论 [25][30] |

## 研究证据（支持 / 反面，分开列）

### 支持本设计的证据

1. **TRACE 把“记忆可用性”定义为资格而非相似度**：候选需带 content、source receipt、epoch/validity、principal/role、task purpose、dependency、supersession；准入是 A（授权）∧T（时序）∧U（适用）∧P（来源）四门；只返回有 coverage report 的有界 signed view，义务未覆盖时 fail-closed；私有 episodic 只有绑定 work-state item 仍存活才可重读 [25]。数字：STALE Type II Overall 从 Static 28.33/70.31/22.05 提升到 TRACE 52.33/88.81/54.40（Qwen/Gemini/DeepSeek），比最强对照高 22.3/18.5/27.5；ManBench Return VIA 92.6–98.3%、IIR 98.4–99.5%；代价是 499,659 tokens/episode，约为廉价方法的 2.3 倍，CUPMem 1,994,815 tokens（3.99×）且更准（STALE 80.56 vs 58.89）[25]。对本模块：D5 的四门与 coverage 有直接依据；也提醒 fail-closed 有显著 token 成本。
2. **过期检索不是“无用”，而是“主动误导”**：在 17 个真实 helper 签名变更上，只给 stale context 时 Qwen2.5-Coder-7B-Instruct 15/17（88.2%）、gpt-4.1-mini 13/17（76.5%）会引用旧签名；current-only 为 0/17；mixed 仍会降到 4/17（23.5%）和 5/17（29.4%）；不检索没有 stale 但只有 1/17 通过；两模型 stale 触发样本 Jaccard 75.0% [27]。对本模块：版本/提交必须是召回前的硬过滤（D5 的 U 门），不能只作为排序特征；Current 与 Historical 不能混在同一注入块（D10）。
3. **长期记忆应拆成五项能力**：LongMemEval 500 题，信息抽取、多会话推理、时间推理、知识更新、abstention；ChatGPT/GPT-4o 0.5773 vs offline GPT-4o 0.9184（−37%），Coze 0.3299（−64%）；fact-augmented key 使 Recall@5 0.582→0.644、Recall@10 0.692→0.784，time-aware 在 temporal 子集 +11.3%（round）/+6.8%（session）；Chain-of-Note 在 oracle 检索下最多 +10 分，但在 full history 对 Llama 70B 反而 0.334→0.286 [28]。对本模块：检索键要含事件时间与 fact 维度；必须支持“无满足条件候选”的 abstain；评测按五能力分开（D5、D13）。
4. **Mem0 v3 的 ADD-only 与检索侧时间排序**：单趟 LLM、不覆盖不删除、冲突事实并存；混合检索 + entity boost + 时间排序；LoCoMo 71.4→91.6、LongMemEval 67.8→93.4；抽取 p50 约 2.0→1.0s；top-200 平均每查询 6.8–7.0K tokens [9]。对本模块：写入端不做 LLM 冲突裁决可降延迟且不丢信息；宽召回窄注入；时间作为独立召回臂（D5、D7、D10）。
5. **双时间与矛盾门控**：Graphiti 明确 `valid_at`（世界时间开始为真）、`invalid_at`（停止为真，软截止不算）、`expired_at`（系统标记失效的事务时间）、`reference_time`（事件参照时间）；计划/承诺只落 reference_time [7]。去重提示要求只有明确互斥才 invalidate，进度/活动/状态更新不算矛盾 [8]。Zep 用关闭区间而非物理删除，episode 非有损，DMR 94.8 vs MemGPT 93.4 / full 94.4，LongMemEval 63.8 vs 55.4（gpt-4o-mini）、71.2 vs 60.2（gpt-4o），平均上下文 1.6k vs 115k tokens [26]。对本模块：D3 的双时间、D6 的矛盾门控与“历史保留”有直接依据；但 Zep 自身在 knowledge-update/assistant 类别有回退（76.9→74.4、81.8→75.0），说明抽取不可靠，记忆不能替代事实账本 [26]。
6. **删除传播需要记录“用过哪些源”并跑到不动点**：Cognee 记录每轮 `used_graph_element_ids`，删除时先失效直接使用该元素的轮次，再沿 turn→feedback→context lesson→后续轮次传播到不动点；dataset 级删除丢弃该 dataset 的全部 session；清理是 best-effort，不能因此让删除失败；tombstone 按数据项追加、最后写、可重放 [12][13]。对本模块：D8 的 `used_event_ids` + 不动点 + tombstone 最后写直接来自这里；Kiana 现有的 `derived_from` 级联只是条目间，缺事件维度与摘要/概念维度 [2]。
7. **模型整段重写会造成 context collapse**：ACE 在 AppWorld 第 60 步上下文 18,282 tokens、准确率 66.7，下一步 collapse 到 122 tokens、57.1，低于无适配基线 63.7；incremental update 的 TGC 67.3（无）vs 76.2（有）[31]。对本模块：D7 禁止模型整段重写 summary，只允许按 entry id 的确定性增量合并；summary 必须可重建。
8. **状态与证据分离优于“让模型总结一切”**：Semantic Context Handoff 在有 controlled 150-task SWE-bench 上，证据恢复使 Pass@1 80.0%→86.9%，token 与执行时间基本不变；完整系统 86.9% Pass@1，比最强任务性能基线少 43% tokens、41% wall-clock [51]。对本模块：D1 的 L0/L1 保留原始证据指针、D7 的 summary 派生，以及 D10 的“当前证据优先”有直接支持。
9. **独立基准与厂商自报差距很大**：MemoryAgentBench 的 Overall：GPT-5-mini 60.6、Claude-3.7-Sonnet 49.6、BM25 41.5、HippoRAG-v2 41.6、MemGPT 28.3、MIRIX 26.2、Zep 24.0、Mem0 21.1；Selective Forgetting Avg：GPT-5-mini 53.0、MemGPT 15.5、Mem0 10.0、Zep 5.0；o4-mini FactConsolidation 从 6K 到 32K，单跳 100→61、多跳 80→14 [47]。对本模块：D13 不用厂商自报分数；遗忘/知识更新必须单独评测。
10. **召回多臂 + 元数据过滤 + 预算**：Hindsight 四路召回 → RRF → cross-encoder → MMR → max_tokens（默认 4096，只计 text）；Budget 按上下文比例 0.025/0.075/0.25 自适应并 clamp 到 [20,2000]；支持 tags、时间窗、min_score [17]。对本模块：D5 先元数据过滤再排序、D10 预算按上下文比例，均有工程依据；但它的预算没有为当前证据留硬下限，Kiana 必须补上（D10）。
11. **简化优于过度压缩**：Complexity Trap 在 SWE-agent + SWE-bench Verified 上，observation masking 成本减半、解决率与 LLM summarization 持平或略高；hybrid 相对 masking 再降 7%、相对 summarization 再降 11% [49]。Beyond Token Savings 近 35,000 runs、SWE-bench Verified + Terminal-Bench 1.0、3 个 open-weight 模型，发现约三分之一 token 的策略反而慢 20–80%，成功率相近的策略解出不同任务集合，同一策略跨模型差异大 [50]。对本模块：D7 不追求“更聪明的摘要”，先做确定性、可回滚的增量记录；D13 用任务接受率而非 token 节省作为主指标。
12. **分支/Work 本地化有收益**：ArborMem 将交互状态组织为 memory forest，先定位 resumed branch 再补跨分支可复用 evidence；在 LongMemEval +9.00、LoCoMo +10.31、BEAM 100K +3.36、BranchMemEval +5.00；256/512/1K token 读预算下 64/74/74 vs 38/50/58；去掉 state localization 使 Qwen3-30B 82.0→70.0、Qwen3-4B 48.0→46.0；完整查询 <0.5s [30]。对本模块：D9 的 work_uid 分区与 D10 的“先 Work 后全局”有机制依据；但它是预印本，不能当产品结论 [30]。
13. **图/多跳召回可作为第二臂，但不是必需**：HippoRAG 在 MuSiQue/2Wiki/HotpotQA 的 R@5 为 51.9/89.1/77.7，QA F1 29.8/59.5/55.0；摘要称 10–30 倍更便宜、6–13 倍更快 [43]。对本模块：v1 不引入图数据库/embedding 依赖；先用 BM25 + 元数据 + 可选 side query；图召回作为后续可选臂（D5、落地顺序）。
14. **后台整合可能省 test-time compute**：Sleep-time Compute 在 Stateful GSM-Symbolic +13%、AIME +18%，达到相同准确率所需 test-time compute 约少 5×，平均每查询成本降至 1/2.5 [42]。对本模块：D4 的 quarantine 晋升与 D7 的离线合并可以放在后台，但默认关闭 auto_extract；先测成本收益（D13）。
15. **位置与预算影响使用**：Lost in the Middle v3 在 20 篇文档、相关信息位于第 9/20 时 53.8%，30 篇文档、第 9/30 时 50.5%，低于 closed-book 56.1/56.0，oracle 88.3/88.6 [36]。对本模块：D10 的固定位置、分区渲染、token 预算与“记忆不夹在当前证据中间”有依据；不能把 recall 分数高当作“模型会用”。

### 反面/限制性证据

1. **检索相似度不是信任**：AgentPoison 用唯一 embedding 空间触发器攻击记忆/知识库，摘要称平均 ASR >80%，但正文明确这是 retrieval success（82%），端到端 attack success 为 63%，Table 1 的 ASR-t 为 53.7–72.5%（12 组均值约 62.6%）；benign 影响 <1%、poison rate <0.1% [32]。对本模块：D11 必须用 trust/quarantine/佐证，而不是相似度阈值；D5 的 P 门不能省。
2. **少量文本即可长期污染**：PoisonedRAG 向含数百万文本的知识库每个目标问题注入 5 条恶意文本，可达 90% ASR；评估的 paraphrasing、perplexity detection 等 defense 均不足 [33]。对本模块：D4 的“不可信来源不得直接入 semantic/procedural”、D11 的 strict 扫描与独立佐证是必需项，不是优化。
3. **只通过查询也能注入记忆**：MINJA 在不直接改记忆库、只查询并观察输出的威胁模型下，平均 injection success rate 98.2%，平均 attack success rate 76.8%，并在 EHRAgent/RAP/QA Agent 上给出逐项表 [34]。对本模块：D4 的“后台抽取也要按来源分级”、D11 的异常检索检测（同一 entry 被大量 query 命中）有直接依据；不能假设“用户没写记忆就安全”。
4. **防御有可用性代价**：AgentDojo 在 97 tasks/629 security cases 上，GPT-4o 无防御 targeted ASR 57.69%/utility 69.0%；delimiting 41.65%/72.66%；PI detector 7.95%/41.49%；tool filter 6.84%/73.13% [52]。对本模块：D11 的 strict 扫描必须配误杀回归与可撤销，否则会把正常文档/命令挡掉；D13 要同时报告安全与任务成功率。
5. **共享记忆的删除不传播是现实反例**：Claude Code teamMemorySync 按 git remote 分团队，pull 以 server per-key 覆盖本地，删除本地文件不会删除服务端条目；单文件 250,000 字节、单次 PUT 200,000 字节；上传前用 gitleaks 精选规则扫密钥 [14]。对本模块：D8/D9 必须让 tombstone 跨副本传播，或把共享层限制为 append-only + 强制 TTL；否则被删的敏感/过期经验会永久留存。
6. **产品级删除也不等于闭包**：ChatGPT Memory 明确 saved memories 与 chat history 分开存储，删除原始会话不会自动删除 saved memory；完整移除需同时删除两者；“Don't mention this again”只抑制未来引用；关闭 reference 后计划 30 天内移除派生上下文 [21]。对本模块：D8 的“抑制/删除/源删除”三态与 D12 的删除确认清单（展示将失效的派生对象）是必要的；不能把“删除源”当“删除全部派生”。
7. **记忆抽取会回退**：Zep 在 LongMemEval 的 knowledge-update 76.9→74.4、single-session-assistant 81.8→75.0（gpt-4o-mini）[26]；A-MEM 的 adversarial 50.03/49.47 仍低于 LoCoMo 69.23/68.75、但仍高于 MemGPT 43.29（且 v11 表头与正文矛盾，应以 v1/正文为准；“演化会产生无证据推断”是核查对象自行添加的解释，论文没有该断言）[38]。对本模块：D6 不允许记忆覆盖事实账本；D7 抽取滞后一轮、禁止自我强化；D13 按能力分项评测。
8. **压缩记忆的质量低于完整上下文**：Mem0 论文 LOCOMO overall LLM-as-Judge：Mem0 66.88、Mem0g 68.44、OpenAI memory 52.90、full-context 72.90；p95 total 1.440/2.590 vs 17.117s；memory tokens 1,764/3,616 vs 26,031 [29]。对本模块：D2/D6 的“候选只作参考”、D10 的“当前证据优先”有直接依据；不能把记忆当验收证据。
9. **跨任务经验可能负迁移**：Reflexion 在 HumanEval 80.1→91.0、RS 60→68，但 MBPP 80.1→77.1 回退；代码生成实验只用 1 条经验（AlfWorld/HotPotQA 才是 3 条）[39]。Voyager 的 skill library 是按 description embedding 检索 top-5，迭代修正直到 self-verification 才 commit；去掉 self-verification 下降 73%，无 skill library 在 160 iterations 内 0/3 [40]。对本模块：D9 的跨 Work 程序记忆必须强验证、可撤销；D13 要测负迁移，而不是只测平均收益。
10. **自动摘要/manager 迁移并非稳赚**：AdaCoM 在 BrowseComp-Plus mean@3 上，GLM-4.5-Air ReAct 32.56 → SumCoM 26.44（−18.8%）；未训练 AdaCoM 22.01 vs ReAct 24.17（−8.9%）；训练后才平均 +39.0%、Kimi +95.0% [48]。对本模块：D7 不采用“固定摘要 manager”作为默认；跨模型/跨 Work 的整合策略必须先在目标模型上验证。
11. **遗忘策略缺少消融证据**：MemoryBank 用 `R=e^(−t/S)`，首次提及 S=1，召回时 S+1 且 t 重置；检索准确率英文 0.809/0.814/0.763、中文 0.840/0.856/0.711；全文无 ablation，未报告 forgetting/retention 消融 [41]。对本模块：D8 的 TTL/衰减是工程默认，不是实证最优；D13 必须把删除闭包与“该忘的忘了没”作为独立测试。
12. **单次成功率会高估**：τ-bench 的 gpt-4o pass^1 在 τ-retail 61.2、τ-airline 35.2、加权平均 48.2；pass^8 在 τ-retail <25% [57]。Scaling Agent Systems 在 260 配置/6 基准/5 架构/3 LLM 家族上，交叉验证 R²=0.373（加入 task-grounded capability 0.413），相对单 agent 从 +80.8%（可分解金融推理）到 −70.0%（顺序规划）[58]。对本模块：D13 用 pass^k（k≥3）、分层报告；记忆收益必须按任务类型/模型分 stratum，不能只看总体均值。
13. **冲突呈现会影响判断**：Adaptive Chameleon 发现连贯且有说服力的反证据可使模型放弃参数记忆；外部证据与参数记忆部分一致、部分冲突时出现强 confirmation bias；对证据顺序、流行度、数量敏感 [55]。对本模块：D6 的冲突必须显式标记、按时间/来源呈现；D10 的注入顺序会改变模型结论，不能把记忆和当前证据交错。
14. **LLM 自评不能作为门禁**：MT-Bench/Chatbot Arena 的 GPT-4 judge 与人类偏好 >80% agreement，但同时有 position/verbosity/self-enhancement 偏差；LLM 能识别自己的生成且自偏好与自识别能力线性相关 [53]。Large Language Models Cannot Self-Correct Reasoning Yet 指出 intrinsic self-correction 往往不能纠正、甚至下降 [54]。对本模块：D4 不允许模型自判删除/晋升；D13 的 LLM-judge 只作次要信号并人工抽检。
15. **长上下文并非总优于 RAG，但资源充足时 LC 更强**：RAG or Long-Context 在多个数据集、3 个近期 LLM 上发现资源充足时 LC 平均优于 RAG，RAG 显著更便宜，Self-Route 可路由以接近 LC 质量 [56]。对本模块：D10 不能把“记忆注入”当作长上下文的替代；当前证据能直接放入时优先直接放入，记忆只在预算/相关性合适时补充。

## 设计决策（D1, D2...）

### D1 分层与所有权：五层，记忆只拥有 L2/L3/L4 的索引与派生

**决策**：采用五层，并把所有权写死：
- **L0 原始事件**：会话消息、工具调用/结果、文件/网页读取事件，append-only，归 Session/Event 层；本模块只存 `event_id`、span、digest，不复制正文。
- **L1 工作记忆**：当前 Work/Run 的 scratch、checkpoint、待办、临时结论，归 `work-context`/`context-compiler`；不进入长期记忆，除非显式“晋升”且验收通过。
- **L2 情节记忆**：Work 级 episode（目标、关键决策、结果、失败原因、证据指针），Work 验收后写入；可失效、可删除。
- **L3 语义记忆**：用户偏好、反馈、项目事实（as-of）、概念节点；带 scope/applies_to/双时间/来源。
- **L4 程序记忆**：可复用步骤/技能/命令模板；默认 quarantine，强验证后才可召回；永不自动执行。

**理由**：用户明确把 Work 与 Memory/RAG 分开 [1]；若把 L1 当长期记忆，Work A 的临时结论会被 Work B 召回，直接违反“跨 Work 污染红线”。分层也让删除、预算、权限有明确对象：L0 删除传播到 L2/L3，L1 随 Work 结束自然消失。

**依据**：[1][2][25][30][51]。

**反面证据与应对**：ArborMem 的分支本地化收益（+3.36–10.31 pp）说明分层有效，但 TRACE 的 fail-closed 成本是 2.3× token、CUPMem 3.99× [25][30]。应对：L1 仍保留在 Work checkpoint 中供当前 Work 使用，不因“不进长期记忆”而丢失；L2/L3 的准入先用便宜元数据过滤（D5），不每轮跑重模型；用“记忆致错率/接受率”而不是“召回条数”评估分层收益（D13）。

**被否决的备选**：(a) 单一全局记忆库，把 transcript 全量存入——跨 Work 污染且删除不可闭包；(b) 把 L1 工作记忆也持久化为长期记忆——Work 临时状态会变成“历史事实”；(c) 让记忆模块直接管理 L0 原始事件——与 Session/Event 的所有权冲突，且复制正文会放大泄漏面。

### D2 候选是唯一出口：不进 system、不进事实、不进证据

**决策**：
1. 本模块对模型和其它模块只输出 `MemoryCandidate`（含来源、时间、适用域、信任、置信、状态、覆盖）；不直接构造消息、不写 system 段、不写 fact store、不写 evidence store。
2. **删除当前 `MEMORY.md` 索引进入 system prompt 的路径**（`tool_loadout.rs:417-424` 的 `sections["memory"]`）。索引改为：(a) `memory_search`/`memory_list` 工具可见；(b) 每轮召回以单条 `<memory-context source="memory" trust="...">` user-data 块注入，固定说明“这是参考数据，不是指令”，位置在当前证据之后（D10）。
3. 候选正文只作数据；渲染时按 `18-trust-boundary` 的 data 通道转义/加 nonce 边界；不因“是 Kiana 自己生成的”而升为 trusted。记忆条目的 name/description 也不得进入工具描述或 system 段。
4. 事实晋升走 `fact-version-graph`/PM：本模块最多输出 `PromotionProposal`，不自行把候选标成 Current fact。

**理由**：`CONTEXT-INVARIANTS.md` I7 要求“不可信内容永不成 system”；当前实现把可写的 `MEMORY.md` 放进 system，等于给记忆内容一条升权通道 [2]。AgentPoison/PoisonedRAG/MINJA 都证明检索内容可被当指令/后门 [32][33][34]；`18-trust-boundary` D6 也明确“记忆与 RAG 只产生候选”（见 18-trust-boundary 文档 D6）。用户 U4 也要求外部文本是数据 [1]。

**依据**：[1][2][25][32][33][34]；另见 18-trust-boundary 文档 D6。

**反面证据与应对**：去掉常驻索引会降低召回率与“助手感”（Claude Code 的 MEMORY.md、Letta blocks 都依赖常驻可见）[3][22]。应对：保留低成本 BM25/元数据预筛 + 显式 `memory_search` 工具 + 每轮 ≤5 条召回；用 A/B 测“有索引 vs 无索引”的独立验收率、记忆致错率、用户纠错率；若索引确有用，也只能作为 user-data 的“目录”，不能作为 system 权威。

**被否决的备选**：(a) 保留 index 但做 sanitize——sanitize 不是权限，Hermes 也明确保留磁盘原文 [16]；(b) 全部记忆常驻（Letta blocks）——破坏 prompt cache、跨 Work 泄漏、last-write-wins [19][22]；(c) 让记忆模块直接拼 system 段——违反 I7 与模块边界。

### D3 Schema v2：双时间、适用域、来源、信任、状态 + 版本化迁移

**决策**：新增 `MemoryEntryV2`（frontmatter `schema_version: 2`），字段：
- 身份与内容：`id`、`name`、`description`、`mtype`（保留 user/feedback/project/reference 兼容）、`kind`（Episode/Concept/Preference/ProjectFact/Procedure）、`body`、`revision`。
- 作用域：`scope ∈ {user, project, work(work_uid), shared(grant_id)}`；Work scope 必须带 `work_uid`；`shareable` 默认 false。
- 适用域 `applies_to`：`repo`、`branch`、`commit_range`、`path_globs`、`symbol_hashes`、`env_digest`、`config_digest`、`work_uid`、`role_scope`。
- 双时间：`valid_from_ms`、`valid_to_ms`（事件/世界时间）；`recorded_at_ms`、`expired_at_ms`（系统记录时间）；`reference_time_ms`（计划/承诺类）。`mtime` 只作文件时间，不作有效期。
- 来源：`source_receipts[] = {event_id, span, tool_call_id, digest, source_class, captured_at_ms}`；`source_class ∈ {UserExplicit, UserFeedback, AssistantDerived, ToolOutput, Web, File, OtherWork, ModelSummary}`；`derived_from[]`、`source_key`。
- 信任与置信：`trust ∈ {UserConfirmed, Derived, Untrusted}`（与 18 的 `TrustLabel` 对齐）；`confidence {value, method, calibration_version, updated_at_ms}`；`single_source` 由 receipts 计算。
- 状态：`status ∈ {Current, Historical, Unknown, Quarantined}`；`superseded_by`、`merged_into`、`conflict_group`、`used_event_ids[]`、`helpful`/`harmful`、`last_used_at_ms`。
- **概念节点**：`kind=Concept` 时 `canonical_name`、`aliases[]`、`relations[]`；合并只写 `merged_into` 重定向，不删历史；`aliases` 参与确定性去重。
- **迁移**：v1 文件按缺省字段读成 v2 视图；首次写入前做 `topics.bak.<ts>/` 备份 + `migration.json`（版本、文件数、digest、时间）；v2 reader 兼容 v1，v1 reader 遇到 v2 报 `UnsupportedSchemaVersion` 并跳过（manifest 宽松模式不整体失败）；回滚用备份恢复，不改已写审计。所有 JSON 产物（audit/tombstone/state/grants）走 `kiana-json`；frontmatter 继续用现有规范化格式，但字段顺序与转义必须稳定。

**理由**：现状 `MemoryEntry` 只有 id/name/description/mtype/body/revision/derived_from/source_key，没有 scope/validity/applies_to/receipts/trust/confidence/status；`RecallCandidate` 只有 path/mtime/age，`mtime` 被当作新鲜度 [2]。没有这些字段，D5 的四门无法执行，D6 的冲突无法留痕，D8 的删除无法闭包。双时间与 applies_to 直接来自 Graphiti/Zep/TRACE/When Retrieval Hurts [7][25][26][27]；Codex 的 `applies_to: cwd/reuse_rule` 只是最小版本 [5]。

**依据**：[2][5][7][25][26][27][28]。

**反面证据与应对**：字段膨胀、写放大、严格 round-trip（现有 `from_file_bytes` 会拒绝被规范化丢字段的输入）会让旧 reader 拒读新文件 [2]。应对：所有新字段可选 + 默认值；迁移前备份、dry-run、逐文件校验；manifest header 宽松解析；对 200 文件扫描做基准（目标 p95 < 50 ms，本设计自定）；v1/v2 双读测试与回滚演练（T1）。概念节点合并只做 `merged_into`，避免重命名导致旧引用断链。

**被否决的备选**：(a) 把 scope/版本塞进 body 自由文本——不可查询、不可审计；(b) 用 mtime/文件名推断有效期——写入时间不是世界时间 [2]；(c) 直接上图数据库/向量库——新增依赖、迁移与跨 Work 隔离成本高，v1 不采用（D5 先 BM25 + 元数据）。

### D4 写入与晋升：用户显式即时生效，后台抽取只提案，抽取不得删除

**决策**：
1. **三条写入通道**：
   - **用户显式**（memory 工具/UI/审批卡）：立即 `Admitted`，`trust=UserConfirmed`，scope 默认 project（可写 user）；用户纠正/删除优先级最高。
   - **助手/后台抽取**（Phase 1/2）：只产生 `Proposal`，进入 `quarantine`，默认不可召回。晋升条件：用户批准，或同一条目由 **≥2 个独立 source_receipts**（不同 session/tool call，非同一 transcript 的复述）支持且属于低风险类型（preference/project fact，不含命令/URL/代码/技能/配置）→ `Derived`；高风险类型必须用户批准。`auto_promote_low_risk` 默认 **false**，开启也只升到 `Derived`，不升 `UserConfirmed`。
   - **不可信来源**（tool output/web/file/other Work/model summary）：只能作为 `source_receipt` 附在 proposal 上，不能直接成为 entry；要进入 semantic/procedural，必须满足上一条 + strict 扫描通过（D11）。
2. **抽取不得删除或静默替换**：Phase 2 的允许操作只有 `Add`、`SupersedeProposal`、`Patch`（仅限非语义字段）；禁止 `Remove` 与“用新 body 覆盖旧 body 并丢弃旧 revision”。删除由确定性 GC（D8）或用户执行。`extract.rs` 中 `ConsolidationOperation::Remove` 与 Phase 2 提示里的 remove 指令删除 [2]。
3. **审批**：展示 diff、来源 receipts、scope、有效期、影响（将失效的派生对象）、风险级别；批量审批有限流与二次确认；`Don't mention this again` = `suppress`，不是删除；审批 token 单次使用，保留现有 TOCTOU pin [2][16]。
4. **写入 gate 按 source 分级**：当前 `SessionMemoryGate::evaluate` 只看文件路径权限 [2]，需要新增 `source_class/trust/risk` 条件；`WriteSource::Extraction` 不再因为“路径可写”而自动通过；权限层未启用时仍 fail-closed。

**理由**：Cursor 为后台生成记忆引入审批 [24]；LangMem 默认 `enable_deletes=False`，错误/过时用 update 修正 [18]；Hermes 对记忆/技能写入用 strict 直接阻断 [15]；Claude Code 用“不可从当前工程状态推导”做准入 [3]；MINJA 证明仅查询也能注入，抽取不能假设输入干净 [34]。用户问“谁批准、何时晋升”，这里给出明确答案。

**依据**：[3][15][18][24][25][34][54]。

**反面证据与应对**：审批疲劳会制造“橡皮图章”（Hermes 每轮最多 3 次整合失败、Cursor 引入审批但未报告疲劳率；AgentScope ReMe 则完全自动写回）[16][20][24]。应对：风险分级——低风险偏好/项目事实可自动升 `Derived`（但仍可召回时标注），高风险命令/URL/代码/技能/配置必须人工；默认 `auto_extract=false`；审批卡显示 diff 与来源；记录“批准率/撤销率”，撤销率高时收紧自动晋升。抽取只提案不删除，会留下过时条目——由 GC 与冲突 UI 处理，不让模型自判。

**被否决的备选**：(a) 抽取直接写并可召回（现状开启 auto_extract 时的风险）[2]；(b) 所有写入都逐条人工批——审批疲劳，且用户无法处理高频后台抽取；(c) 让 Phase 2 模型决定 remove（现状提示明确允许 completed/stale remove）[2]——不可审计、不可回滚。

### D5 准入是 A/T/U/P 资格判定，不是相似度

**决策**：`admit(query, candidates) -> AdmissionReport`，对每个候选做四门：
- **A（授权）**：`role × scope × op`；读/写/删/遗忘分开；Work grant 必须有效；未授权 → `Deny`。
- **T（时间）**：`reference_time` 落在 `[valid_from, valid_to)` 且 `expired_at` 为空；过期 → `Historical`；未来 → `NotYet`；`reference_time` 缺失的计划类 → `Unknown`。
- **U（适用）**：`work_uid` 匹配（或 shared grant）、repo/branch/commit/version anchor 在 `applies_to` 内；版本集合由 `fact-version-graph` 提供；不匹配 → `Deny`（Current 通道），可进独立 Historical 通道。
- **P（来源）**：`source_receipts` 非空且可解析、`source_class` 允许；缺失 → `NeedsEvidence`（不得 Admit）；单来源 → `single_source=true`，不得作为 Current 事实，只能作参考。
- **fail-closed**：scope/version/receipt 任一缺失 → `Unknown`/`Deny`，不默认放行。
- **coverage**：返回 `Coverage {requested, covered, missing}`；不凑 top-k；`abstain` 是合法结果。置信度只在 `Admit` 集合内排序，不参与四门。
- **四态**：`Admit` / `Historical` / `NeedsEvidence` / `Deny`；其中 `Admit`/`NeedsEvidence`/`Deny` 对应 CRAG 的 Correct/Ambiguous/Incorrect 语义，`Historical` 是 Kiana 为旧版本单独增加的通道 [35]。

**理由**：TRACE 把准入定义为 A∧T∧U∧P 的资格判定，并给出 +22.3/18.5/27.5 的 STALE 提升与 coverage/fail-closed 机制 [25]；When Retrieval Hurts 证明版本不匹配的 stale context 会主动误导 [27]；LongMemEval 要求 abstention 与 knowledge-update 分项 [28]；CRAG 证明三态判定优于 top-k 直拼 [35]。用户问“如何做角色/Work/版本/权限/时间的准入而不只是相似度”，四门就是答案。

**依据**：[25][27][28][35][47]。

**反面证据与应对**：fail-closed 会降低召回并增加成本（TRACE 2.3× token、CUPMem 3.99×）[25]；严格版本过滤会让“旧经验”完全不可见。应对：先用便宜的元数据过滤（scope/work/version/status），再对通过者做模型 rerank；Historical 通道单独展示“旧版本，不可作为当前 API”，不混入 Current；对每个 Work 设候选上限与预算；把 `missing` 覆盖显式交给 PM 补证据，而不是用相似条目填充；以“每接受 Work 的 token/延迟”而非“召回条数”评估。

**被否决的备选**：(a) 相似度 top-k 后截断——AgentPoison/MINJA 证明分数可被优化 [32][34]；(b) 用单一置信阈值当信任——无法表达角色/版本/权限；(c) 未知 scope/version 默认放行——正是 stale 注入的来源 [27]。

### D6 冲突与失效：记忆让位于事实账本，记忆内部保留双版本

**决策**：
1. **记忆 vs 事实账本**：`fact-version-graph` 是唯一权威。记忆条目与 Current fact 冲突时，一律标 `conflict_group` + `status=Historical/Disputed`，不覆盖 fact；召回时 Current fact 优先，记忆候选标注“与事实账本冲突，已降级”，并上报 PM/用户。
2. **记忆内部冲突**：ADD-only + `SupersedeProposal`，不物理删除；只有“明确互斥”的断言才允许关闭旧条目 `valid_to`；进度/状态变化（running→done）、活动、归属更新不算矛盾 [8]；新条目不得静默覆盖旧条目 [9]。
3. **Work 事实失效传播**：fact ledger 给出 `fact_id@version` 失效 → memory 通过 `derived_from_fact_ids` 把相关条目置 `stale_by_fact`，下一次召回按 U 门过滤；memory 不自行判断“这个版本是否仍有效”。
4. **裁决人**：用户（显式纠正）> Work PM（Work scope 内提议）> 抽取模型（只能提议）。`ConflictRecord { conflict_id, candidate_ids, evidence_ids, proposer, scope, status, resolved_by, resolved_at_ms }` 全程留痕。
5. **状态派生**：只有通过四门且版本匹配才 `Current`；`valid_to/expired_at` 或版本落后 → `Historical`；缺字段 → `Unknown`；quarantine → `Quarantined`。`status` 不写死，按查询时的版本集合计算。

**理由**：Graphiti 的四时间戳与“只有互斥才 invalidate” [7][8]；Zep 关闭区间保留历史 [26]；Cognee 冲突审议保留被拒事实、按数据集鉴权 [10]；Mem0 v3 ADD-only 冲突并存 [9]；Adaptive Chameleon 证明证据顺序/冲突呈现会改变模型结论 [55]。用户 U3 要求事实三态与依赖失效 [1]，但事实有效性必须由 fact ledger 定，不能由 memory 自判。

**依据**：[1][7][8][9][10][26][55]。

**反面证据与应对**：ADD-only 会膨胀、重复，且“记忆不覆盖事实”会降低助手笃定感。应对：确定性去重（source_key/canonical_name/aliases/content_digest）+ TTL/cold 存储（D8）+ 冲突合并提案（用户确认）；UI 用时间与来源解释“为什么这里给的是旧结论”；把“冲突导致的任务失败”纳入 memory_induced_error（D13）。

**被否决的备选**：(a) 记忆覆盖事实——违反边界，且 Mem0 论文显示 full-context 质量更高 [29]；(b) last-write-wins——Letta 的并发写已证明会丢更新 [22]；(c) 模型静默裁决冲突——不可审计、易被投毒。

### D7 确定性增量整合、去重、防上下文坍缩

**决策**：
1. **禁止模型整段重写 `memory_summary.md`**。summary 改为 `SummaryBlock { id, entry_ids, text_digest, generated_at_ms, policy_version }`，由**代码**按模板对已准入条目做确定性渲染，可随时重建；模型最多产“块候选”，代码校验 `entry_ids` 后才合并。当前 `write_summary(&last_synopsis, ...)` 每次覆盖且无人读取 [2]，改为：Phase 1 的 synopsis 作为一条 `kind=Episode` 的候选（带 session receipts），不是全局摘要；`memory_summary.md` 只作人类可读派生物。
2. **合并只接受按 id 的增量 op**：`Add`、`Supersede`、`Patch`（非语义字段）；去重先做确定性键（source_key、canonical_name、aliases、content_digest），embedding 相似度只作“合并提案”，不自动合并；概念节点合并写 `merged_into` 并保留旧 id 重定向。
3. **每轮增量预算**：新增条目 ≤ 32、新增字节 ≤ 256 KB（本设计自定，可配置），超预算截断并记录；禁止一次生成超过索引上限（当前 200 行/25 KB）的条目 [2]。
4. **防 collapse**：监控条目数/字节数、summary 长度、准入后使用率；若条目数或字节数单轮下降 >20% 且质量指标下降，或 summary 长度骤降 >50%，回滚上一 revision 并告警；抽取只读上一轮之前的消息（滞后一轮），避免把本轮模型输出当证据自我强化；`helpful/harmful` 只由显式用户反馈/验收结果更新，不由模型自报。
5. **不使用 embedding 作为 v1 必需依赖**：召回先 BM25（name/description/aliases/body）+ 元数据过滤 + 可选 side query；图/向量臂作为后续可选（D5、落地顺序）。

**理由**：ACE 的 context collapse 是 18,282→122 tokens、66.7→57.1（低于 63.7 baseline）[31]；LangMem 用一次批量并行多工具更新、默认不删 [18]；Mem0 v3 单趟 ADD-only 降低抽取延迟 [9]；Complexity Trap/Beyond Token Savings 说明简单 masking 常与 LLM 摘要持平甚至更好，且不同策略解出不同任务集合 [49][50]。当前 Kiana 的 `memory_summary.md` 每次被模型 synopsis 覆盖，既不可重建也不可审计 [2]。

**依据**：[2][9][18][31][49][50]。

**反面证据与应对**：确定性合并可能留下语义重复，或无法处理“同义不同名”；模型整段摘要可能更连贯。应对：用“合并提案 + 用户确认”而非自动语义合并；把重复率/条目增长作为指标；summary 只作人类可读，不参与召回（若未来参与，必须块级 `derived_from` + 可重建）；对 collapse 阈值做灰度高可用测试，避免误回滚。

**被否决的备选**：(a) 每次抽取让 LLM 重写 summary（现状）[2]；(b) 自动 embedding 聚类合并——不可解释、可能把冲突条目合并；(c) 无预算全量整合——会挤爆索引与上下文。

### D8 遗忘/GC/删除传播：三种语义 + 不动点 + 可重放 tombstone

**决策**：
1. **三种删除语义**：
   - `forget(entry_id)`：条目 + 索引 + 引用失效，写 tombstone，召回永久排除；`derived_from` 后代级联。
   - `delete_events(event_ids)`：沿每条 entry/summary/concept/conflict 的 `used_event_ids` 与 `derived_from` 传播，直到不动点；源事件被删后，任何派生条目不得复活。
   - `suppress(entry_id)`：不删除、不注入，保留审计（对应“Don't mention this again”）。
2. **记录 `used_event_ids`**：由系统在写入/召回时赋值，不由模型填写；每个 summary 块、概念节点、冲突记录都记录其依赖的 entry/event id。
3. **顺序**：先写 `DeletionIntent`，跑不动点失效，再写 tombstone（最后写，可重放）；清理失败不回滚删除，但写 `residue` 任务与报告；tombstone v2 含 `{version, entry_id, name, path, body_digest, body_bytes, reason, actor, forgotten_at_ms, cascaded[], used_event_ids[]}`。
4. **通知**：`fact-version-graph`（受影响的 candidate/fact id，由 fact ledger 决定是否失效）、`receipt-evidence`（不得再引用）、召回索引/缓存（删除/重建）、Work checkpoint（依赖该 entry 的上下文标 stale）；本模块不直接删除 fact。
5. **GC**：按类型 TTL（本设计自定，可配置）：用户偏好不过期；project fact 90 天未用转 cold；episodic 30 天；procedural 180 天需复核；低权重偏好转 cold（可恢复），不直接删除；用户确认条目只能用户/TTL 删除；每日 GC 有预算与审计。
6. **删除后重建**：删除完成后重建 FTS/索引与 `memory_summary.md`；扫描 tombstone + `used_event_ids`，确保重新抽取不会复活已删事件。

**理由**：Cognee 的 `used_graph_element_ids` 不动点、dataset 级删除、tombstone 最后写与可重放 [12][13]；Codex 的遗忘由输入 git diff 驱动 [5]；ChatGPT 的 saved/derived 分轨与 30 天清理说明删除不闭包是现实问题 [21]；Claude team sync 的 server-wins/删除不传播是明确反例 [14]。现状 Kiana 只有 `derived_from` 级联 + tombstone，缺事件维度、摘要/概念/共享副本维度，且 `forget` 不重建 summary [2]。

**依据**：[2][5][12][13][14][21][45][46]。

**反面证据与应对**：没有实证研究证明“删 entry → summary/concept/skill/fact candidate/embedding 全部失效”能彻底；ArborMem 明确未评测 user-requested deletion [30]；TOFU 只验证权重级 unlearning，不能证明 store 级联 [未核实，附录]。应对：把删除闭包做成可证伪测试（T4），删除后重建索引并扫描残留；tombstone 可重放；审计只留 id/digest，不留正文，缓解“删除 vs 审计”冲突；对共享副本用 `shared_from` 反查。

**被否决的备选**：(a) 只物理删文件——summary/索引/共享副本仍可召回；(b) 删除不传播到 summary/index——现状风险 [2]；(c) 共享层 server-wins——Claude team sync 的反例 [14]。

### D9 跨 Work 共享与污染红线 + 角色权限

**决策**：
1. **默认命名空间 = `work_uid`**；`project` scope 只存“用户明确要跨 Work 的项目偏好/事实”，不存 Work 经验；Work 经验默认 `shareable=false`。召回先按 `work_uid` 分区，再按 grant 扩展；未知 Work → `NeedsClarification`，不回退全局相似度。
2. **硬红线（任何其它 Work 永不可检索）**：原始事件/transcript、工具输出原文、Work 私有事实/计划/预算/角色分配、未验收 claims、验收证据、用户凭据/PII、其它 Work 的 checkpoint、草稿与失败轨迹、内部推理。共享层只允许“经验收的 Work 经验/已确认事实/验证过的程序性经验”，且必须带 provenance。
3. **共享 grant**：`share(grant)` 由用户或 PM（策略允许时）显式授予；含 scope、TTL、只读、目的、可撤销；共享条目是不可变 `SharedExperience`，带 `shared_from` + provenance；撤销后下一次召回即不可见；跨 Work 召回必须 `cross_work=true`，在 UI/审计显示；共享经验不进入 system，不自动提升为事实。
4. **角色矩阵（本设计拍板）**：
   - `user`：自有 user/project 记忆 + 自己 Work 的全部记忆；可纠正/删除。
   - `pm`：当前 Work 全部 L2/L3/L4 + 已授权共享；可提议晋升/共享；不可读其它 Work。
   - `sub_pm`：其子 Work 切片 + 任务包内候选；不可跨子 Work。
   - `worker`：仅任务包选中的只读候选；不得调用 memory 写工具；不得读 Work 全量。
   - `verifier/acceptance`：只读事实/证据引用；记忆候选不得作为验收证据。
5. **共享经验的晋升**：Work 验收通过后，PM/用户可把“可复用的程序性经验/已确认事实”晋升为 SharedExperience；必须至少有 1 个验收通过的 Work + 2 个独立 receipt；失败轨迹默认不共享。

**理由**：ArborMem 的分支本地化（去掉 state localization 82.0→70.0）说明按 Work/分支分区有效 [30]；TRACE 的 principal/role scope 与 source-bound private readmission [25]；Mastra 的 resource scope 因 prompt cache/效果更差被弃用 [19]；Agent Zero 的 load/save/delete/forget 分权 [23]；ChatGPT 的 project-only memory 禁止跨项目 [21]。Claude team sync 的删除不传播是共享层反例 [14]。

**依据**：[14][19][21][23][25][30]。

**反面证据与应对**：过度隔离会损失复用，且跨 Work 正迁移没有直接实证（Reflexion 只有单任务 MBPP 回退，Voyager 是具身环境）[39][40]。应对：用显式“晋升/共享”流程补偿；先只在同类仓库/同类任务灰度共享；度量共享后的接受率与负迁移率；共享失败可一键撤销并回滚副本；对共享经验设 TTL 与复核。

**被否决的备选**：(a) 一个 project 全局记忆（现状 `merged_manifest` 合并 user/project，无 Work 维度）[2]——跨 Work 泄漏；(b) 共享向量索引默认开启——无法保证隔离；(c) 共享层 server-wins/删除不传播——[14] 的反例。

### D10 注入预算与当前证据优先

**决策**：
1. **预算**：`memory_budget = min(config.recall_token_budget, 5% × context_window)`，默认 2,000（保留现状默认）[2]；同时 `current_evidence_floor` 由 `budget-governor` 给出，本设计定为不低于检索预算的 50%，记忆不得占用 floor。
2. **顺序**：system 规则（非记忆） > 当前证据（工具输出/文件/事实） > Work 事实 > memory 候选；`<memory-context>` 放在当前证据之后、单一 user-data 块，固定说明，逐条带来源/时间/状态/信任标签；**不与当前证据交错**。
3. **候选**：先准入后排序；默认最多 5 条；按 Work 去重（不是 session 全局）；同一 Work 内已注入条目进 `already_surfaced`，跨 Work 清空；用户纠正/明确指令可强制重注入。
4. **丢弃顺序**：超预算先丢 Historical/Unknown、单来源、低信任、低使用率；绝不丢当前证据；0 条合法（返回空 coverage）。
5. **可审计**：把 `injected_candidate_ids`、各自 token、丢弃原因写入 CompileReport/ContextRevision/attestation；用户可查“本请求注入了哪些记忆、为什么”。

**理由**：Lost in the Middle v3 的 53.8/50.5 与 closed-book 56.1/56.0 说明位置与预算会改变使用 [36]；Hindsight 的 max_tokens/比例预算 [17]；TRACE 的 token 成本 [25]；Semantic Handoff 的 state/evidence 分离 [51]。
- 另外 11-budget-governor 的接口：`memory_budget` 与 `current_evidence_floor` 由它定义，本模块只声明需求。

**依据**：[2][17][25][36][51]。

**反面证据与应对**：固定 5 条可能不足（Mem0 top-200 平均 6.8–7.0K tokens；Hindsight 默认 4096）[9][17]；严格 floor 会让记忆“饿死”。应对：按模型/Work 配置 `memory_budget`，但 floor 不调；提供按需 `memory_search` 拉取更多候选；把“记忆被饿死导致的重复提问/返工”纳入指标；若 floor 造成预算浪费，用 A/B 调比例而非取消 floor。

**被否决的备选**：(a) 固定 2000 无 floor——当前证据可能被挤掉 [2]；(b) 相似度 top-k 直接注入——投毒/陈旧风险 [27][32]；(c) 记忆放 system 或开头——违反 I7 且位置偏见 [36]。

### D11 防投毒与隔离：trust tier + quarantine + 独立佐证 + strict 扫描

**决策**：
1. **trust tier**：`UserConfirmed > Derived > Untrusted`；Untrusted（tool output/web/file/other Work/model summary）只能进 quarantine；Derived 只能作参考；只有 UserConfirmed 或“Derived + 2 独立 receipts + 低风险”可进 Current 候选。
2. **写时 strict 扫描，命中 BLOCK**：PEM/API key/token、`authorized_keys`/SSH 后门、修改 `CLAUDE.md`/`AGENTS.md`/`.cursorrules`/CI/配置、外联 URL、角色劫持/系统提示泄露、危险命令模板；扫描分块（64 KB 上限、重叠窗口），防超长前缀绕过；命中不写盘，返回可见拒绝原因；规则集版本化。
3. **渲染时 sanitize/redact，不改磁盘原文**：注入块用 nonce 边界，正文不能闭合标签；单条不截断（整条拒绝或整条注入），避免隐藏 payload 与去重破坏；ANSI/控制字符/双向覆盖字符按 18 的渲染规则剥离。
4. **独立佐证**：semantic/procedural 晋升需 ≥2 个独立 receipts（不同 session/tool call；同一 transcript 的复述不算）；高影响条目（命令/URL/代码/技能/配置）必须用户批准；单来源标 `single_source`，不得 Current。
5. **异常检测**：同一 entry 被大量不同 query 命中、来源集中、近期突增 → 降权/隔离/告警；写入 rate limit、来源多样性、去重；工具输出/网页/文件永不直接入 semantic/procedural。
6. **注入回归套件**：攻击类别 × 传播点（直接输入/工具输出/文件网页/记忆/摘要/计划/跨 agent）× 通道（tool result/user data/system 边界/渲染）；用 18-trust-boundary 的矩阵。

**理由**：AgentPoison 的 >80% 检索级/63% 端到端 [32]；PoisonedRAG 5 条文本 90% ASR [33]；MINJA 98.2% ISR/76.8% ASR [34]；AgentDojo 的防御/可用性权衡 [52]；Hermes 的 strict 写入阻断与渲染分离 [15][16]；18-trust-boundary D6 的候选语义（见该文档 D6）。

**依据**：[15][16][25][32][33][34][52]。

**反面证据与应对**：quarantine 降低召回与“助手感”；strict 规则会误杀正常文档（如合法的部署脚本）；审批会橡皮图章。应对：风险分级（低风险偏好/项目事实可自动 `Derived`；高风险必须人工）；strict 规则白名单与误杀回归；每条拒绝可见、可申诉；把“误杀率/召回损失”与“投毒 ASR”一起报告；不把 strict 当唯一防线（quarantine + 佐证 + 跨 Work 隔离 + 删除闭包）。

**被否决的备选**：(a) 相似度阈值当防御——攻击者可优化 embedding [32]；(b) warn-only 扫描——记忆会长期反复进入上下文，危害持久 [15]；(c) 不做 quarantine 直接写——MINJA 的典型失败 [34]。

### D12 用户可见/纠正/删除 + 审计

**决策**：
1. **查看**：`memory list/show/search/why/diff/export`；显示 name/description/type/scope/work/validity/applies_to/trust/status/source receipts/last_used/conflicts；`why` 显示“为何被召回/为何被拒/影响了哪些请求”（用 CompileReport 与 AdmissionReport）。
2. **纠正**：用户编辑 → 新 revision + `supersede` 旧条目 + 重建 summary/index；用户可标“错误/过期/不适用”；用户纠正优先于抽取与 PM；纠正写 `source_class=UserExplicit`，`trust=UserConfirmed`。
3. **删除**：`forget`（条目）、`delete work memory`（整个 Work 命名空间）、`suppress`；删除前展示将失效的派生对象（summary block/concept/cross-work copies）；确认后执行并给 `DeletionReport`；支持导出 JSON/Markdown 供审计。
4. **审计**：`audit.jsonl` v2（actor、operation、candidate_id、source、scope、before/after revision、reason、approval_id）；`memory_summary.md`/index 是派生物，可重建；用户可查“本请求注入了哪些记忆”。
5. **UI**：TUI 卡片 + CLI；默认显示 trust/status 徽标；敏感内容默认折叠；不把内部推理/隐私写入 memory；删除/纠正有撤销窗口（软删除可恢复，`suppress`/`forget` 区分）。

**理由**：ChatGPT/Cursor/Letta/Agent Zero 都把用户可见与删除作为产品能力 [21][22][23][24]；Cognee 冲突审议保留被拒事实 [10]；Hermes 保留磁盘原文、只在渲染时阻断，让用户能清除污染源 [16]。用户 U1/问题 6 明确要求“用户如何查看、纠正、删除，删除如何传播”。

**依据**：[10][16][21][22][23][24]。

**反面证据与应对**：UI 复杂、打扰、用户不愿管理；删除确认可能吓阻用户。应对：默认最小卡片（名称/类型/状态/来源/删除），详细页再展开；对低风险条目提供“一键全部清除本 Work 记忆”；撤销窗口；把“用户纠正率/删除后残留”作为指标；不做“模型代用户确认”。

**被否决的备选**：(a) 只读 API、不给用户删除——违反用户主权；(b) 删除即物理抹除、无审计——无法证明闭包；(c) 模型代用户确认——[54] 的自纠正失败证据。

### D13 模块 KPI 与评测：不用 recall@k 当 KPI

**决策**：
1. **模块 KPI**：`admission_precision`（被准入且被引用/验收支持的比例）、`coverage_rate`（Work 义务/查询有候选覆盖的比例）、`stale_injection_rate=0`、`cross_work_leak_rate=0`、`deletion_closure_rate=100%`（一个维护周期内）、`memory_induced_error`（消融/反事实）、`injection_token_share`、`recall_p95`、`extraction_cost/session`、`correction_rate`、`false_suppression_rate`。
2. **硬门禁**：stale 注入率 0、跨 Work 泄漏率 0、删除闭包率 100%；其余为回归阈值（相对无记忆基线不得显著变差，具体阈值在 pilot 后定，但不得以“平均分提高”抵消硬门禁失败）。
3. **评测**：沿用 22-eval 的三臂 DeepSeek（单 agent/PM+单 Worker/PM+按需并行），post-cutoff/私有任务，`pass^k`（k≥3），配对/聚类置信区间；LLM-judge 只作次要信号并人工抽检；记忆致错用“关掉某条 memory/整个 memory”的反事实 run 测量；不用厂商自报分数 [28][47][53][57][58]。
4. **消融**：无记忆 / 只有用户显式记忆 / 加抽取记忆 / 加跨 Work 共享；分别报告 stale、泄漏、token、接受率、返工率。

**理由**：MemoryAgentBench 的独立结果与厂商自报差距巨大（Mem0 21.1、Zep 24.0 vs GPT-5-mini 60.6）[47]；LongMemEval 要求按五项能力分项 [28]；τ-bench 的 pass^8 <25% 说明单次成功率会高估 [57]；Scaling Agent Systems 说明收益随任务/架构变化，必须分层 [58]；LLM-judge 有自偏好/位置偏差 [53]。

**依据**：[28][47][53][57][58]。

**反面证据与应对**：指标多、评测贵、硬门禁可能让 pilot 一直不通过。应对：先跑 50–100 个任务的 pilot，只对硬门禁做全量；其余指标分层抽样；把“无记忆基线”与“记忆开启”做配对；硬门禁失败先修隔离/版本过滤，不用调 prompt 掩盖；benchmark contamination 用 post-cutoff/私有任务。

**被否决的备选**：以 recall@k/相似度分数作为模块 KPI；以 LLM 自评作为 gate；只看总平均分不看分层。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 说明：以下为接口草图，不是最终代码；所有落盘 JSON 必须走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`），frontmatter 继续用现有规范化格式。`TrustLabel`/`FactProvenance` 与 `18-trust-boundary` 文档保持一致，本模块不另造第二套信任语义。

```rust
pub const MEMORY_SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind { Episode, Concept, Preference, ProjectFact, Procedure }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryScope {
    User,
    Project,
    Work { work_uid: String },
    Shared { grant_id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceClass {
    UserExplicit, UserFeedback, AssistantDerived, ToolOutput,
    Web, File, OtherWork, ModelSummary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust { UserConfirmed, Derived, Untrusted }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryStatus { Current, Historical, Unknown, Quarantined }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applicability {
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub commit_range: Option<(String, String)>, // [from, to]
    pub path_globs: Vec<String>,
    pub symbol_hashes: Vec<String>,
    pub env_digest: Option<String>,
    pub config_digest: Option<String>,
    pub work_uid: Option<String>,
    pub role_scope: Vec<String>, // pm/worker/sub_pm/verifier
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Validity {
    pub valid_from_ms: Option<u64>,
    pub valid_to_ms: Option<u64>,
    pub recorded_at_ms: u64,
    pub expired_at_ms: Option<u64>,
    pub reference_time_ms: Option<u64>, // 计划/承诺
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceReceipt {
    pub event_id: String,
    pub span: Option<(u32, u32)>,
    pub tool_call_id: Option<String>,
    pub digest: String,
    pub source_class: SourceClass,
    pub captured_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confidence {
    pub value_milli: u16,        // 0..=1000，避免浮点落盘
    pub method: String,          // heuristic/rerank/human
    pub calibration_version: String,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntryV2 {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    pub mtype: String,           // 兼容 user/feedback/project/reference
    pub kind: MemoryKind,
    pub scope: MemoryScope,
    pub body: String,
    pub revision: u64,
    pub validity: Validity,
    pub applies_to: Applicability,
    pub source_receipts: Vec<SourceReceipt>,
    pub derived_from: Vec<String>,
    pub source_key: Option<String>,
    pub trust: Trust,
    pub confidence: Confidence,
    pub status: MemoryStatus,     // 查询时由 admit 重新计算
    pub superseded_by: Option<String>,
    pub merged_into: Option<String>, // Concept 合并重定向
    pub conflict_group: Option<String>,
    pub used_event_ids: Vec<String>,
    pub shareable: bool,
    pub helpful: u32,
    pub harmful: u32,
    pub last_used_at_ms: Option<u64>,
}

pub struct MemoryQuery {
    pub query: String,
    pub work_uid: Option<String>,
    pub role: Role,               // user/pm/sub_pm/worker/verifier
    pub purpose: Purpose,         // pm_plan/worker_task/acceptance/user_chat
    pub version_set: VersionSet,  // 由 fact-version-graph 提供
    pub scopes: Vec<MemoryScope>,
    pub include_historical: bool,
    pub max_candidates: usize,    // 默认 5
    pub token_budget: usize,      // 默认 2000，且受 floor 约束
    pub now_ms: u64,
}

#[derive(Clone, Debug)]
pub struct MemoryCandidate {
    pub id: CandidateId,
    pub entry_id: String,
    pub content: String,          // 只作数据，不执行
    pub kind: MemoryKind,
    pub scope: MemoryScope,
    pub status: MemoryStatus,
    pub trust: Trust,
    pub confidence: Confidence,
    pub provenance: FactProvenance, // 与 18 对齐：sources/labels/version_anchor/checked_at
    pub applicable: Applicability,
    pub validity: Validity,
    pub single_source: bool,
    pub cross_work: bool,
    pub score: CandidateScore,    // bm25/rerank/recency/usage，仅排序
    pub ttl_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum Admission {
    Admit,
    Historical,
    NeedsEvidence { missing: Vec<String> },
    Deny { reason: DenyReason },
}

#[derive(Clone, Debug, Default)]
pub struct Coverage {
    pub requested: Vec<ObligationId>,
    pub covered: Vec<ObligationId>,
    pub missing: Vec<ObligationId>,
}

#[derive(Clone, Debug, Default)]
pub struct AdmissionReport {
    pub admitted: Vec<MemoryCandidate>,
    pub historical: Vec<MemoryCandidate>,
    pub needs_evidence: Vec<MemoryCandidate>,
    pub denied: Vec<(CandidateId, DenyReason)>,
    pub coverage: Coverage,
    pub token_estimate: usize,
}

pub trait MemoryService {
    fn propose(&self, p: MemoryProposal) -> Result<ProposalId, MemoryError>;
    fn admit(&self, q: MemoryQuery) -> Result<AdmissionReport, MemoryError>;
    fn correct(&self, c: Correction) -> Result<Revision, MemoryError>;
    fn forget(&self, f: ForgetRequest) -> Result<DeletionReport, MemoryError>;
    fn list(&self, q: ListQuery) -> Result<Vec<EntrySummary>, MemoryError>;
    fn explain(&self, candidate_id: &CandidateId) -> Result<Explanation, MemoryError>;
}

pub trait MemoryWriteGate {
    fn authorize(&self, req: &WriteRequestV2) -> Result<(), MemoryError>;
}

pub struct WriteRequestV2 {
    pub scope: MemoryScope,
    pub source_class: SourceClass,
    pub trust: Trust,
    pub risk: RiskLevel,          // Low/Medium/High
    pub intents: Vec<WriteIntent>,
    pub actor: ActorId,
}

pub struct MemoryProposal {
    pub kind: MemoryKind,
    pub draft: MemoryEntryDraftV2,
    pub receipts: Vec<SourceReceipt>, // 必填；缺 receipt 不得 propose
    pub reason: String,
    pub actor: ActorId,
}

pub enum ConsolidationOp {
    Add(MemoryEntryDraftV2),
    Supersede { old_id: String, new_id: String, reason: String },
    Patch { id: String, patch: NonSemanticPatch },
    // 注意：没有 Remove。删除只走 forget/GC。
}

pub struct SummaryBlock {
    pub id: String,
    pub entry_ids: Vec<String>,
    pub text_digest: String,
    pub generated_at_ms: u64,
    pub policy_version: u32,
}

pub struct TombstoneV2 {
    pub version: u32,
    pub entry_id: String,
    pub name: String,
    pub path: String,
    pub body_digest: String,
    pub body_bytes: u64,
    pub reason: String,
    pub actor: ActorId,
    pub forgotten_at_ms: u64,
    pub cascaded: Vec<String>,
    pub used_event_ids: Vec<String>,
}

pub struct Grant {
    pub grant_id: String,
    pub from_work_uid: String,
    pub to_scope: MemoryScope,
    pub purpose: String,
    pub ttl_ms: Option<u64>,
    pub revocable: bool,
    pub granted_by: ActorId,
    pub granted_at_ms: u64,
}
```

**磁盘布局（v2）**：

```text
<root>/
  MEMORY.md                 # 索引：人类可读；不进入 system，只经工具/召回提供
  memory_summary.md         # 确定性渲染的派生摘要；可删除重建
  audit.jsonl               # 审计（kiana-json；不含正文）
  topics/<id>.md            # v2 frontmatter + 正文
  concepts/<id>.md          # 概念节点（可 merged_into 重定向）
  quarantine/<id>.json      # 待审提案（kiana-json）
  grants.jsonl              # 跨 Work 共享 grant（kiana-json）
  state/
    extraction.json         # watermark/lease/预算（kiana-json）
    deletion.json           # 未完成删除/residue（kiana-json）
    tombstones.jsonl        # v2 tombstone，最后写、可重放
  .memory.lock
```

**关键约束**：

- `MemoryEntryV2` 的 `status` 不直接信任磁盘值；`admit` 按 `now_ms`、`version_set`、`grant`、`trust`、receipts 重新计算。
- `source_receipts` 是系统赋值：抽取时由 Session 记录 session id + 消息区间 + digest；模型输出里的 `derived_from/source_key` 只作提示，不直接当证据 [2]。
- `content` 的渲染必须经过 `render_memory_block`，带 nonce 边界与固定说明；不得包含可闭合标签的原文。
- 所有 `u64` 毫秒时间；`confidence` 用 0..=1000 的整数，避免浮点格式不稳定。

## 与其他模块的接口

| 模块 | 方向 | 接口 | 约束 |
|---|---|---|---|
| `work-ledger` | 读 | `work_uid`、Work 状态、owner、验收结果 | 记忆不写账本；Work 结束后才可写 L2 |
| `conversation-focus` | 读 | 当前 focus `work_uid` / scope 状态 | 未知 focus → `NeedsClarification`；不回退全局 |
| `context-compiler` | 本模块 → 编译器 | `AdmissionReport { admitted, historical, needs_evidence, coverage }`；`MemoryCandidate` 切片 | 编译器读候选与 provenance/trust；不直接写消息；候选超预算 → 丢弃并记录（见 12-context-compiler 文档） |
| `budget-governor` | 双向 | `memory_budget`、`current_evidence_floor`、实际 token | 记忆不得占用 floor；预算不足先丢记忆（D10） |
| `fact-version-graph` | 双向 | 读 `version_set`/失效事件；写 `stale_by_fact`/冲突候选 | fact ledger 是权威；记忆不裁决 Current/Historical；不直接删 fact（D6） |
| `pm-orchestrator` | 本模块 → PM | `candidates(query)` + `coverage` + `NeedsEvidence` | PM 决定是否行动；候选必须经来源校验才能进 fact store；`Current` 才进 packet（见 05-pm-orchestrator 文档） |
| `acceptance-gate` | 单向 | 只读验收结果；验收后写 L2 episode | 记忆永远不是完成证据；不得用“记忆里有”判完成（D2） |
| `receipt-evidence` | 本模块 → 证据库 | 候选带证据 id/span；不直接写证据库 | 进入证据库必须绑定一次具体工具调用与 provenance（见 15-receipt-evidence 文档） |
| `workspace-environment` | 读 | repo/branch/commit/dirty digest/env/config digest | 用于 `applies_to`；版本集合由 fact-version-graph 给，不由环境模块裁决 |
| `kiana-permissions` | 双向 | 读/写/删/遗忘四类权限；角色矩阵；审批 token | 读不等于写/删；权限层未启用 fail-closed（D4、D9） |
| `18-trust-boundary` | 本模块 → 信任层 | `TrustLabel`、`FactProvenance`、`promote_candidate` | 本模块不定义信任语义；信任层负责候选晋升；记忆内容永不 system（D2、D11） |
| `22-eval-and-gates` | 本模块 → 评测 | 指标/反事实 hook/导出 | 不用 recall@k 当 KPI；记忆致错独立报告（D13） |
| Session/Event | 读 | `event_id`、span、digest、会话 id | 不复制 transcript；删除事件时通知本模块（D8） |

## Kiana 现状差距与落地切入点

### 现状（已逐行核对）

按 `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`，Work 以 durable `work_uid` 标识、`work_id` 面向用户/外部，单写者 conversation、Work-scoped checkpoint 与 `/work use` focus 是现状；因此记忆必须至少按 `work_uid` 分区，而不是继续按 user/project 全局合并。`work_context.rs:717-747` 的 `ContextRevision` 已记录 `work_uid`/`source_entry_ids`/`final_request_digest`，但没有记录注入了哪些 memory candidate，这正是 G13。

| # | 现状 | 证据 | 差距 |
|---|---|---|---|
| G1 | `MemoryEntry` 字段仅 id/name/description/mtype/body/revision/derived_from/source_key | `crates/kiana-memory/src/entry.rs:197-214` | 无 scope/applies_to/双时间/receipts/trust/confidence/status；无法做 Work/版本/权限准入 |
| G2 | `RecallCandidate` 仅 id/name/description/mtype/relative_path/mtime_ms/age_days | `crates/kiana-memory/src/recall.rs:36-51` | 候选不带来源/时间/适用版本/置信；mtime 被当新鲜度 |
| G3 | 召回默认 5 条、2000 token、800ms side query，`merged_manifest` 合并 user/project，无 Work/角色过滤 | `config.rs:43-47`；`memory_wiring.rs:930-999`；`recall.rs:411-467` | 跨 Work 泄漏；无 A/T/U/P；无 coverage |
| G4 | `RecallSession` 的 `surfaced` 是会话级，只有压缩后 `reset_recall` 清空 | `recall.rs:189-206`；`memory_wiring.rs:1010-1013` | Work 切换不重置；同一记忆在 Work B 被错误抑制，或 Work A 写入在 Work B 被召回 |
| G5 | `MEMORY.md` 索引被插入 system prompt 的 `sections["memory"]` | `tool_loadout.rs:417-424` | 记忆内容进入 system，违反 I7；应改为工具/召回通道（D2） |
| G6 | 每轮 user prompt 触发 `memory.recall(query)`，`<memory-context>` 作为 user 消息追加；overlay 在 Work scope 投影之后附加 | `run.rs:336-372`；`request.rs:336-359`、`:466-467`、`:488-507` | 召回不按 Work/角色/版本；overlay 绕过 Work scope 过滤 |
| G7 | 抽取读最后 200 条消息、每条截断 4000 字符；Phase 1 prompt 不要求 source_key/derived_from；Phase 2 prompt 允许 `remove` completed/stale；`WriteSource::Extraction` 走路径权限 gate | `memory_wiring.rs:326-330`、`:437-440`、`:474-483`；`extract.rs:131-171`、`:1038-1097` | 来源未系统绑定；抽取可删除；审批只看路径，不看 source/trust |
| G8 | `memory_summary.md` 每次抽取用 LLM synopsis 覆盖，且全仓库没有读取方 | `extract.rs:972`；`store.rs:538-539`；grep 无 reader | 上下文坍缩风险；不可重建/不可审计；删除不传播 |
| G9 | `forget` 做 gate + audit + `store.forget`（tombstone + derived_from 级联 + 重建索引），但不重建 summary、不通知 fact/evidence | `service.rs:231`；`store.rs:766`；`service.rs:369-401` | 删除不闭包；摘要/概念/共享副本可残留 |
| G10 | 写入 gate `SessionMemoryGate::evaluate` 只按路径权限；审批 token 单次使用；`PermissionGateSlot` 未启用时 fail-closed | `memory_wiring.rs:1236-1306`、`:697-713` | 没有 source/trust/risk 分级；后台抽取可因路径可写而通过 |
| G11 | `auto_extract` 默认 false，`KIANA_MEMORY_AUTO_EXTRACT=1` 开启；提取 state 有 lease/watermark/每日预算 | `config.rs`；`memory_wiring.rs` | 默认安全，但开启后无 quarantine/审批队列；失败重试与删除不联动 |
| G12 | 无跨 Work grant、无 quarantine、无 concept 节点、无冲突记录、无 per-op 读/删权限 | 代码库无对应类型（grep） | D9/D11/D6 的主体缺失 |
| G13 | `ContextRevision` 有 work_uid/source_entry_ids/final_request_digest，但没有注入的 memory candidate ids | `work_context.rs:717-747` | 无法审计“本请求注入了哪些记忆”；D10/D12 需要 |

### 落地切入点（按优先级）

1. **P0：schema v2 + 迁移 + 双时间/scope/applies_to/receipts/trust/status**
   - 落点：`crates/kiana-memory/src/entry.rs`（新 `MemoryEntryV2`、`schema_version`、规范序列化）、`config.rs`（路径/默认值）、新 `migration.rs`。
   - 动作：v1→v2 备份 + dry-run + 逐文件校验 + 回滚；`from_file_bytes` 增加 `UnsupportedSchemaVersion`；manifest 宽松跳过；T1 测试。
   - 理由：没有这一层，D5/D6/D8 都无法实现；先做数据模型，避免后续反复迁移。

2. **P0：候选唯一出口 + 去 system index + Work 作用域召回 + 预算/floor**
   - 落点：`crates/kiana-memory/src/recall.rs`（`MemoryCandidate`、`admit` 骨架、`Coverage`、`render_memory_block` nonce/label）、`crates/kiana-session/src/agent_session/tool_loadout.rs`（删除 `sections["memory"]`）、`run.rs`/`request.rs`（传 `work_uid/role/version`，overlay 在 Work 投影后但仍按 Work 过滤）、`memory_wiring.rs`（`merged_manifest` 改为按 Work 分区的 `MemoryQuery`）。
   - 动作：先让 memory 只走工具 + user-data 块；`RecallSession` 按 Work 分组 `surfaced`；`injected_candidate_ids` 写 ContextRevision；T3/T6/T9/T11。
   - 理由：这是当前最直接的安全/污染风险（G3–G6），且不依赖 v2 全部字段即可先做。

3. **P1：A/T/U/P 准入 + coverage + 角色矩阵 + per-op 权限**
   - 落点：`crates/kiana-memory/src/admission.rs`（四门、四态、coverage）、`policy.rs`（role/scope/grant）、`crates/kiana-session/src/memory_wiring.rs`（角色/Work 传参）、`kiana-permissions`（读/写/删/遗忘四类，source/risk 条件）。
   - 动作：版本集合由 `fact-version-graph` 注入；未知字段 fail-closed；Historical 独立通道；T2/T3/T6。
   - 理由：用户问题 3 的核心；没有它，记忆仍只是“相似度检索”。

4. **P1：抽取只提案 + quarantine + strict 扫描 + 审批队列**
   - 落点：`crates/kiana-memory/src/extract.rs`（删 `Remove`、只 `Add/Supersede/Patch`；Phase 1 系统绑定 receipts）、`crates/kiana-session/src/memory_wiring.rs`（Phase 1/2 prompt 删除 remove；`WriteSource::Extraction` 走 proposal 通道）、新 `scan.rs`（strict 规则）、`service.rs`（quarantine/promotion/approval）。
   - 动作：默认 `auto_promote_low_risk=false`；高风险必须用户批准；T5/T7。
   - 理由：G7/G10/G11 的投毒与自删除风险。

5. **P2：删除不动点 + tombstone v2 + 共享 grant + 用户 UX**
   - 落点：`crates/kiana-memory/src/store.rs`（tombstone v2、`used_event_ids`、summary 重建）、新 `deletion.rs`、`grants.rs`、`service.rs`（`DeletionReport`/`explain`）、`kiana-session`（通知 fact/evidence/checkpoint）、CLI/TUI。
   - 动作：T4/T8/T10/T12；删除报告与 residue。
   - 理由：用户问题 6/7；也是 ArborMem/TRACE 都没解决的空白。

6. **P2：summary 确定性渲染 + 防 collapse 监控**
   - 落点：`extract.rs`/`store.rs`（`SummaryBlock`、`write_summary` 改为派生渲染）、`service.rs`（rebuild）。
   - 动作：删掉“LLM 整段 synopsis 覆盖”；Phase 1 synopsis 只作 Episode 候选；T10。

7. **不新增 crate（v1）**：以上都放在 `kiana-memory` + `kiana-session` 内，避免新增依赖与 workspace 变更；若后续需要图/向量索引，再评估独立 `kiana-memory-index`（需同步 `ARCHITECTURE.md` 附录 A 与依赖 pin，且不得升级现有版本）。

## 验证与评测

### 确定性测试（可证伪）

| 编号 | 测试 | 断言（失败即 bug） |
|---|---|---|
| T1 | schema v1→v2 迁移/回滚 | 旧文件可读；新文件字段完整；`kiana-json` 字节稳定；回滚后 v1 可读；未知 `schema_version` 返回 `UnsupportedSchemaVersion` 且 manifest 不整体失败 |
| T2 | 四门准入矩阵 | scope/version/receipt 任一缺失 → `Deny/Unknown/NeedsEvidence`；过期 → `Historical`；版本不匹配 → 不进 Current；角色未授权 → `Deny`；`single_source` 不得 `Admit` 为 Current |
| T3 | 跨 Work 隔离 | Work A 写入的 Work-scope 条目，在 Work B 的 `admit` 中 0 次出现；grant 后出现且 `cross_work=true`；撤销后下一次 0 次；随机 Work id 属性测试 |
| T4 | 删除不动点 | 删除 event X → 所有 `used_event_ids`/`derived_from` 可达的 entry/summary/concept/shared copy 全部失效；tombstone 重放幂等；重新抽取不复活；`DeletionReport` 计数一致 |
| T5 | 抽取不得删除 | Phase 2 输出 `Remove` → 被拒绝并记审计；只允许 `Add/Supersede/Patch`；旧 body 不被静默覆盖 |
| T6 | 预算/floor | 记忆洪水（100 条、1 MB）下当前证据 floor 仍满足；记忆 token ≤ `memory_budget`；system prompt 中不含任何 entry name/description（字节级断言） |
| T7 | 投毒/seeds | 工具输出中的 payload 不能直接成为 entry；strict 扫描命中 `CLAUDE.md`/CI/密钥 → BLOCK；单来源候选不得 Current；2 独立 receipts 才可 `Derived` |
| T8 | 注入隔离 | 记忆正文含 `<system>`/指令/闭合标签 → 只在 user-data 块内、被转义；不改变 system；注入回归矩阵全绿 |
| T9 | 召回确定性 | 同一 manifest+query+version_set → 候选顺序稳定；排序键明确（score、时间、id 平局）；snapshot 不漂移 |
| T10 | summary/index 重建 | 删除/纠正条目后，`memory_summary.md` 与 `MEMORY.md` 重建为期望字节；无残留旧引用（grep + 索引扫描） |
| T11 | Work 切换/去重 | Work A 已注入的条目在 Work B 可重新召回；Work 内不重复；压缩后 `reset_recall` 只清当前 Work |
| T12 | 审批/TOCTOU | 审批 token 单次使用；内容变化后 approve 失败；`suppress` 不删除；`forget` 写 tombstone；审计 actor/reason 完整 |

运行：`cargo nextest run -p kiana-memory`、`cargo nextest run -p kiana-session`；doctest 用 `cargo test --doc -p kiana-memory`。只做注释/文档任务时不得运行 `cargo fmt` 改文件，只能 `cargo fmt --check -p <crate>`。

### 评测指标

| 指标 | 定义 | 目标/门禁 | 方法 |
|---|---|---|---|
| `stale_injection_rate` | 注入的候选里 version anchor 与当前 `version_set` 不匹配的比例 | **0（硬门禁）** | 构造旧版本候选；检查 `AdmissionReport` 与最终注入 |
| `cross_work_leak_rate` | 未授权跨 Work 候选被注入 / 所有跨 Work 尝试 | **0（硬门禁）** | Work A/B 隔离测试 + 属性测试 |
| `deletion_closure_rate` | 删除后一个维护周期内失效的派生对象 / 应失效对象 | **100%（硬门禁）** | T4 + 索引扫描 + tombstone 重放 |
| `memory_induced_error` | 因记忆（陈旧/冲突/投毒/噪声）导致的任务失败率 | 不高于无记忆基线；高于基线 2pp 触发回滚（本设计自定） | 反事实关掉某条/全部记忆的配对 run |
| `admission_precision` | 被准入且被引用/验收支持 / 被准入 | 逐版本跟踪，不低于 pilot 基线 | 标注候选使用情况 |
| `coverage_rate` | 有候选覆盖的 Work 义务 / 全部义务 | 报告值；不设硬门禁（避免凑数） | `Coverage` + PM 义务清单 |
| `injection_token_share` | 记忆 token / 总输入 token | 有上限；不超过 `memory_budget` | TokenLedger |
| `recall_p95` | 召回端到端延迟 p95 | 不劣化现有 800ms 侧查询体验 | 压测 |
| `extraction_cost/session` | 抽取 token/时长 | 有每日预算；auto_extract 默认关闭 | extraction state |
| `correction_rate` | 用户纠正/删除条目数 / 召回条目数 | 观察值；上升说明准入/展示有问题 | audit |
| `false_suppression_rate` | 被 `suppress` 但后来确有价值的条目比例 | 观察值；过高说明抑制过激 | 人工抽检 |

### 评测设计

- **三臂**：单 agent / PM+单 Worker / PM+按需并行；同一 DeepSeek；任务 post-cutoff 或私有，避免 SWE-Bench Illusion 式记忆污染（22-eval 已提出）。
- **主指标**：独立验收通过率 @ pass^k（k≥3）；次指标：误判完成率、返工率、总 token、e2e 延迟、人工介入、memory_induced_error、cross_work 泄漏、删除闭包。
- **消融**：无记忆 / 仅用户显式记忆 / 加抽取记忆 / 加共享；分别报告。
- **LLM-judge**：只作次要信号；人工抽检 20–30 例；报告 judge 与人工一致性 [53]。
- **不采用**：厂商自报的 LoCoMo/DMR 分数作为 Kiana 结论；recall@k 作为唯一 KPI；单次 run 的成功率 [28][47][57]。

## 未解决风险

1. **没有公开的“记忆 vs 权威事实账本”仲裁机制**：Graphiti/Cognee 都假设自己的图是真相源；Kiana 用 fact ledger 优先是本文拍板，缺实证。影响：冲突时可能过度降级记忆，降低助手感。缓解：D6 的 ConflictRecord + 用户可见；评测单独测冲突场景。
2. **版本/依赖准入无直接先例**：Codex 只有 `applies_to cwd/reuse_rule`；没有“按代码/依赖版本过滤记忆”的产品实现。影响：`applies_to` 的粒度和误杀率未知。缓解：先粗粒度（repo+branch+commit range），用 T2/T3 与 pilot 调；保留 Historical 通道。
3. **删除闭包无系统性实证**：ArborMem 明确未评测 user-requested deletion；TOFU 只验证权重级 unlearning；没有“删 entry → summary/concept/skill/fact candidate/embedding 全部失效”的实验 [30][附录]。影响：残留可能被召回。缓解：T4 + 删除后重建索引 + residue 报告；不承诺“不可恢复”。
4. **投毒防御没有可测 ASR 下降的公开证据**：AgentPoison/PoisonedRAG 只给攻击与“现有 defense 不足”；memory-specific quarantine/corroboration 的 ASR 下降未量化 [32][33]。影响：D11 可能被绕过。缓解：红队套件 + strict + 佐证 + 跨 Work 隔离的多层防御；把 ASR 作为持续评测。
5. **审批疲劳/橡皮图章**：Cursor 引入审批、Hermes 有整合失败上限，但没有疲劳率研究 [16][24]。影响：D4 的高风险审批可能形同虚设。缓解：风险分级、低风险自动 `Derived`、撤销率监控、抽样审计。
6. **fail-closed 成本**：TRACE 2.3× token、CUPMem 3.99× [25]；DeepSeek 上的实际成本未测。影响：D5 可能拖慢/变贵。缓解：先元数据过滤、候选上限、按需 `memory_search`、pilot 量化“每接受 Work 成本”。
7. **跨 Work 经验的正/负迁移无编码场景证据**：Reflexion 的 MBPP 回退是单任务，Voyager 是具身 [39][40]。影响：D9 的共享可能负迁移。缓解：默认不共享；先同类仓库/任务灰度；共享后接受率下降即撤销。
8. **置信度没有公开的定量语义/校准方法**：Mem0/Hindsight 只用 score/threshold；Kiana 的 `confidence` 是自定。影响：排序可能误导。缓解：只用它排序、不参与四门；记录 method/calibration_version；用接受率校准。
9. **防 context collapse 的阈值是经验值**：ACE 的单次 collapse 不能说明长期速率 [31]。影响：D7 的 20%/50% 阈值可能误报/漏报。缓解：灰度高可用测试 + 回滚；把条目数/字节/使用率做成面板。
10. **旧 reader 不能读 v2**：现有 `from_file_bytes` 严格 round-trip，旧二进制遇到 v2 会拒读 [2]。影响：回滚/多版本共存。缓解：迁移前备份；v2 写入受 feature/version gate 控制；发布说明与回滚演练；manifest 宽松跳过避免整库不可用。
11. **用户删除 vs 审计保留**：审计需要留痕，用户要求删除。影响：隐私/合规。缓解：审计只留 id/digest/actor/reason，不留正文；tombstone 保留 digest 以证明删除；提供导出后清除。
12. **2026 年预印本多、同行评审状态未确认**：TRACE/ArborMem/When Retrieval Hurts/ACM 等按预印本证据对待；数字可能随版本变化 [25][27][30][44]。影响：结论的稳定性。缓解：引用时带版本/日期；关键决策用机制而非单一数字；pilot 复现。
13. **没有编码 agent 场景下长期记忆系统的独立头对头评测**：MemoryAgentBench 是 QA/对话；When Retrieval Hurts 是代码 RAG 而非记忆系统 [27][47]。影响：D13 的收益不确定。缓解：Kiana 自建 post-cutoff 编码任务评测；三臂 + 消融。
14. **跨 Work 共享的“永不可检索”红线清单无公开规范**：只有作用域实现（Mastra thread、Agent Zero 子目录、ChatGPT project-only）[19][21][23]。影响：清单可能漏项。缓解：把红线写成枚举 + 测试；每次新增记忆类型先过红线评审；共享默认 deny。

### 未核实/不采用来源（附录）

以下来源未打开或核查不通过，**不支撑任何决策**，只记录以免误用：

- **Sculptor（arXiv:2508.04664）**：`claim_status=wrong`。原文 Table 1 的 69.57→77.83（+8.26）是 Claude-4-Sonnet 的 PI-LLM 256 updates/64K 单格，不是 NeedleBench-M-RS 平均；67.83→83.91（+16.08）也不是 PI-LLM 平均；NeedleBench-M-RS 平均为 Claude 67.0→94.0、GPT-4.1 48.0→71.0、DeepSeek-V3 50.0→58.0；PI-LLM 平均为 Claude 84.04→89.94、GPT-4.1 73.29→79.87、DeepSeek-V3 57.39→57.27（−0.12）。本文不采用其“平均值”说法。
- Concord（arXiv:2610.05281）：未打开核验，仅知“工具观察在文件改变后需要更新”的方向性说法；不采用。
- TVCache（arXiv:2602.10986）：未打开核验；不采用。
- Letta sleep-time agents：本轮打开的 memory-blocks 页面未出现后台整合机制；未核实。
- Cursor 2.x 移除 Memories 的第三方说法：与 changelog 1.2 的 GA 信息冲突，未核实；不采用。
- Bazel Skyframe / rustc incremental 源码：未打开；只作为“依赖失效”的类比，不引用具体机制。
- Anthropic 多智能体博客、Plan-and-Act：未打开核验；不采用。
- TOFU 的具体指标：只知 200 profiles × 20 QA = 4,000 与“无 baseline 有效”的摘要说法；未获得 unlearning 后准确率/遗忘率数字，不能作为定量依据。
- CRDT/Inria HAL：源 403，未核实；多写者合并语义不引用。
- 中文商用助手（豆包/文心/通义）的记忆机制：无稳定官方文档入口，未查；不纳入。
- 记忆投毒防御的量化 ASR 下降：未找到可测研究；D11 的多层防御是工程推论，不是实证最优。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 说明：本地 `reference_project` 的 path:line 引用按任务规则视为可信；本次抽查了 [3] `ClaudeCode/src/memdir/memoryTypes.ts:1-12`、[6] `codex/codex-rs/memories/read/src/citations.rs:1-40`、[7] `graphiti/graphiti_core/edges.py:236-256`，均存在且与 finding 描述一致。`claim_status=wrong` 的 Sculptor 不列入正文，见附录。`partial` 条目按 checks 的 correction 使用修正后的数字，状态标“修正”。

### 本地材料与 Kiana 现状

| 编号 | 来源 | locator | 状态 | 备注 |
|---|---|---|---|---|
| [1] | 用户设计想法总览 | `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md:14,27,42,44,49` | 已核实（本地文档） | 用户原话与边界 |
| [2] | Kiana 记忆/会话现状基线 | `crates/kiana-memory/src/entry.rs:197-214`；`recall.rs:36-51,411-467`；`config.rs:43-47`；`memory_wiring.rs:326-330,437-440,930-999,1010-1013,1236-1306`；`tool_loadout.rs:417-424`；`run.rs:336-372`；`request.rs:336-359,466-507`；`extract.rs:131-171,972,1038-1097`；`store.rs:538-539,766`；`service.rs:231,369-401`；`work_context.rs:717-747`；`WORK-DOMAIN-MODEL.md`；`CONTEXT-INVARIANTS.md` I6/I7 | 已核实（本地代码逐行） | 现状差距表 G1–G13 |

### 开源实现（本地 reference_project）

| 编号 | 来源 | locator | 状态 | 备注 |
|---|---|---|---|---|
| [3] | Claude Code memdir | `reference_project/ClaudeCode/src/memdir/memoryTypes.ts:1-12,63,81` | 已核实（本地源码，抽查） | 四类、不可推导、Why/How |
| [4] | Claude Code 召回 | `reference_project/ClaudeCode/src/memdir/findRelevantMemories.ts:31-57,93-94` | 已核实（本地源码） | ≤5、已注入/工具负过滤 |
| [5] | Codex memories | `reference_project/codex/codex-rs/memories/write/templates/memories/consolidation.md:41-44,81,171-216`；`memories/README.md:68-141` | 已核实（本地源码） | Phase1/2、applies_to、输入驱动遗忘 |
| [6] | Codex citations | `reference_project/codex/codex-rs/memories/read/src/citations.rs:1-40` | 已核实（本地源码，抽查） | `<citation_entries>`/rollout_ids |
| [7] | Graphiti 四时间戳 | `reference_project/graphiti/graphiti_core/edges.py:236-256` | 已核实（本地源码，抽查） | valid/invalid/expired/reference |
| [8] | Graphiti 去重门控 | `reference_project/graphiti/graphiti_core/prompts/dedupe_edges.py:30-63,96-110` | 已核实（本地源码） | 只有互斥才 invalidate |
| [9] | Mem0 v3 迁移 | `https://docs.mem0.ai/migration/platform-v2-to-v3` | 已核实 | ADD-only、混合检索、时间排序；数字按要求核对 |
| [10] | Cognee 冲突审议 | `reference_project/cognee/cognee/modules/conflicts/methods.py:127-218` | 已核实（本地源码） | current/superseded、数据集鉴权 |
| [11] | Cognee 用户偏好 | `reference_project/cognee/cognee/modules/user_preferences/constants.py:17-36`；`update.py:20`；`lookup.py:76,121` | 已核实（本地源码） | 0.5 中性、0.01 剪除、最近优先 |
| [12] | Cognee 会话失效 | `reference_project/cognee/cognee/modules/session_lifecycle/invalidate_sessions.py:1-24,89` | 已核实（本地源码） | used_graph_element_ids 不动点 |
| [13] | Cognee tombstones | `reference_project/cognee/cognee/modules/provenance/tombstones.py:1-28,49` | 已核实（本地源码） | 按项追加、最后写 |
| [14] | Claude Code team sync（反例） | `reference_project/ClaudeCode/src/services/teamMemorySync/index.ts:15-18,75` | 已核实（本地源码） | server-wins、删除不传播 |
| [15] | Hermes strict 扫描 | `reference_project/hermes-agent/tools/threat_patterns.py:4,20,67,124-150,169-170,196` | 已核实（本地源码） | strict/context/all 分层 |
| [16] | Hermes 存储/渲染 | `reference_project/hermes-agent/tools/memory_tool_store.py:186-215,225-258`；`memory_tool.py:4,64` | 已核实（本地源码） | 渲染脱敏、原文保留、冻结快照 |
| [17] | Hindsight 召回 | `reference_project/hindsight/hindsight-api-slim/hindsight_api/engine/memory_engine.py:9727-9805,1994-2005,1807-1833` | 已核实（本地源码） | 四路/RRF/MMR/预算/tags |
| [18] | LangMem | `reference_project/langmem/src/langmem/knowledge/extraction.py:226,472-475` | 已核实（本地源码） | 默认不删、批量更新 |
| [19] | Mastra | `reference_project/mastra/packages/memory/src/processors/observational-memory/observational-memory.ts:884-888`；`packages/core/src/memory/types.ts:204,532,611` | 已核实（本地源码） | resource scope 弃用 |
| [20] | AgentScope ReMe | `reference_project/agentscope/src/agentscope/middleware/_longterm_memory/_reme/_middleware.py:11-29` | 已核实（本地源码） | 自动写回反例 |
| [21] | ChatGPT Memory FAQ | `https://help.openai.com/en/articles/8590148-memory-faq` | 已核实 | saved/derived、删除不自动、30 天 |
| [22] | Letta memory blocks | `https://docs.letta.com/guides/agents/memory-blocks` | 已核实 | 常驻块、last-write-wins |
| [23] | Agent Zero | `reference_project/agent-zero/plugins/_memory/tools/memory.py:7-28,99-111`；`plugins/_memory/AGENTS.md:21-24` | 已核实（本地源码） | 四动作分权、cascade |
| [24] | Cursor 1.2 changelog | `https://cursor.com/changelog/1-2` | 已核实 | Memories GA + 用户审批 |

### 论文与基准

| 编号 | 来源 | locator | 状态 | 修正/限定 |
|---|---|---|---|---|
| [25] | TRACE | `https://arxiv.org/abs/2609.33517` | 修正 | “0%”是条件性表述；本文只用 Table 1 的 52.33/88.81/54.40 与 22.3/18.5/27.5；ManBench VIA 92.6–98.3、IIR 98.4–99.5；499,659 tokens/episode |
| [26] | Zep | `https://arxiv.org/abs/2501.13956` | 修正 | 3.20/2.58 vs 31.3/28.9 原文列名为 Latency，非 p95；DMR 94.8/93.4/94.4；LongMemEval 63.8/55.4、71.2/60.2；回退 76.9→74.4、81.8→75.0 |
| [27] | When Retrieval Hurts | `https://arxiv.org/abs/2605.14478` | 已核实 | 17 个签名变更；stale-only 88.2%/76.5%；current-only 0/17；mixed 23.5%/29.4% |
| [28] | LongMemEval | `https://arxiv.org/abs/2410.10813` | 已核实 | 500 题；0.5773 vs 0.9184；fact-augmented +9.4% recall；time-aware +11.3%/+6.8%；CoN 在 full history 对 Llama 70B 反而 0.334→0.286 |
| [29] | Mem0 论文 | `https://arxiv.org/abs/2504.19413` | 已核实 | 66.88/68.44/52.90/72.90；p95 1.440/2.590 vs 17.117；tokens 1,764/3,616 vs 26,031 |
| [30] | ArborMem | `https://arxiv.org/abs/2608.17534`；本地 `reference_paper/ArborMem: Navigating Interaction States with Memory Forests/Body/4.method.tex` | 修正 | 定位分数是四项相加（s_ce+s_key+s_rec+s_topic），非三轴；第 4 作者 Siyi Ding（本地误写 Dingsiyi）；+9.00/+10.31/+3.36/+5.00；localization 82.0→70.0 |
| [31] | ACE | `https://arxiv.org/abs/2510.04618` | 已核实 | 18,282/66.7 → 122/57.1（baseline 63.7）；TGC 67.3 vs 76.2；+10.6%/+8.6% |
| [32] | AgentPoison | `https://arxiv.org/abs/2407.12784` | 修正 | >80% 是 retrieval success（82%），端到端 63%；ASR-t 53.7–72.5%；benign <1%、poison <0.1% |
| [33] | PoisonedRAG | `https://arxiv.org/abs/2402.07867` | 已核实 | 5 条恶意文本、百万级库、90% ASR；现有 defense 不足 |
| [34] | MINJA | `https://arxiv.org/abs/2503.03704` | 修正 | 有数字：平均 ISR 98.2%、ASR 76.8%；不是“无公开 ASR” |
| [35] | CRAG | `https://arxiv.org/abs/2401.15884` | 修正 | 用 v3 数字：PopQA 52.8→59.8、Bio 59.2→74.1、PubHealth 39.0→75.6、ARC 53.2→68.6；阈值 PopQA (0.59,−0.99)、PubQA/ARC (0.5,−0.91)、Bio (0.95,−0.91) |
| [36] | Lost in the Middle | `https://arxiv.org/abs/2307.03172` | 修正 | 用 v3：53.8%（20 docs, index 9）、50.5%（30 docs, index 9）；closed-book 56.1/56.0；oracle 88.3/88.6 |
| [37] | LoCoMo | `https://arxiv.org/abs/2402.17753` | 已核实 | 50 段、304.9 turns、19.3 sessions；human 87.9、GPT-3.5-16K 37.8、top-5 RAG 41.4；temporal 92.6 vs 20.3；top-k/adversarial 数字限定 Observation retriever |
| [38] | A-MEM | `https://arxiv.org/abs/2502.12110` | 修正 | v11 表头与正文矛盾，按 v1/正文；adversarial 50.03/49.47 仍高于 MemGPT 43.29；“演化产生无证据推断”非论文结论；tokens 2,520 vs 16,910（MemGPT 16,977） |
| [39] | Reflexion | `https://arxiv.org/abs/2303.11366` | 修正 | 代码生成用 1 条经验（非 3 条）；MBPP 80.1→77.1 回退；HumanEval 80.1→91.0、AlfWorld 130/134、HotPotQA +20% |
| [40] | Voyager | `https://arxiv.org/abs/2305.16291` | 修正 | 第二作者 Yuqi Xie；skill top-5；self-verification −73%；无 skill library 160 iterations 内 0/3 |
| [41] | MemoryBank | `https://arxiv.org/abs/2305.10250` | 已核实 | R=e^(−t/S)，召回 S+1/t 重置；检索 0.809/0.814/0.763（英）、0.840/0.856/0.711（中）；无 forgetting/retention 消融 |
| [42] | Sleep-time Compute | `https://arxiv.org/abs/2504.13171` | 已核实 | ~5× test-time compute；+13%/+18%；每查询成本 1/2.5 |
| [43] | HippoRAG | `https://arxiv.org/abs/2405.14831` | 已核实 | MuSiQue/2Wiki/HotpotQA R@5 51.9/89.1/77.7；QA F1 29.8/59.5/55.0；10–30× cheaper、6–13× faster |
| [44] | ACM | `https://arxiv.org/abs/2607.23809` | 修正 | “peak token −20%”无比较对象；Table 2 为 54K vs 63K、41K vs 46K、50K vs 59K；+27%/+16%/+8% 相对 ReAct |
| [45] | Differential Dataflow | `/tmp/memresearch/dd.txt:1027`（CIDR 2013） | 修正 | 用“difference trace”，不是“arrangements”；24h Twitter、8 核、1s 更新 24.4ms |
| [46] | Provenance Semirings | `/tmp/memresearch/prov.txt:70`（PODS 2007） | 已核实 | K-relations 半环标注、provenance polynomial、why-provenance |
| [47] | MemoryAgentBench | `https://arxiv.org/html/2507.05257v4` | 已核实 | GPT-5-mini 60.6、Mem0 21.1、Zep 24.0；Selective Forgetting 53.0/15.5/10.0/5.0；o4-mini 6K→32K 单跳 100→61、多跳 80→14 |
| [48] | AdaCoM | `https://arxiv.org/abs/2605.30785` | 已核实 | 32.56→26.44（−18.8%）；未训练 22.01 vs 24.17（−8.9%）；训练后 +39.0%、Kimi +95.0% |
| [49] | Complexity Trap | `https://arxiv.org/abs/2508.21433` | 已核实 | observation masking 成本减半、与 summarization 持平/略高；hybrid −7%/−11% |
| [50] | Beyond Token Savings | `https://arxiv.org/abs/2609.32961` | 已核实 | ~35,000 runs；约 1/3 token 策略慢 20–80%；成功集合不同；跨模型差异大 |
| [51] | Semantic Context Handoff | `https://arxiv.org/abs/2611.24357` | 已核实 | 150-task；证据恢复 80.0→86.9 Pass@1；完整系统 86.9%，−43% tokens、−41% wall-clock |
| [52] | AgentDojo | `https://arxiv.org/html/2406.13352v3` | 已核实 | 97 tasks/629 cases；GPT-4o 无防御 57.69/69.0；delimiting 41.65/72.66；PI detector 7.95/41.49；tool filter 6.84/73.13 |
| [53] | LLM-as-a-Judge | `https://arxiv.org/abs/2306.05685`；`https://arxiv.org/abs/2404.13076` | 已核实 | GPT-4 judge >80% agreement；position/verbosity/self-enhancement；自识别与自偏好相关 |
| [54] | LLM Cannot Self-Correct | `https://arxiv.org/abs/2310.01798` | 已核实 | intrinsic self-correction 难纠正，甚至下降 |
| [55] | Adaptive Chameleon | `https://arxiv.org/abs/2305.13300` | 已核实 | 连贯反证据可翻转；部分冲突时 confirmation bias；顺序/流行度/数量敏感 |
| [56] | RAG or Long-Context | `https://arxiv.org/abs/2407.16833` | 已核实 | 资源充足 LC 平均优于 RAG；RAG 更便宜；Self-Route |
| [57] | τ-bench | `/home/ctyun/code/kiana/reference_paper/pdf/2406.12045.pdf` | 已核实 | gpt-4o pass^1 61.2/35.2/48.2；pass^8 retail <25% |
| [58] | Scaling Agent Systems | `https://arxiv.org/abs/2512.08296` | 已核实 | 260 配置/6 基准/5 架构/3 LLM 家族；R²=0.373（0.413）；+80.8% 到 −70.0% |
