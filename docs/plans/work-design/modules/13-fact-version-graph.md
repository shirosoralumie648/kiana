# 13 事实版本图与增量失效（Fact & Version Graph）

> 本模块回答一个具体问题：**当工作区、外部资料、配置、环境或模型发生变化时，Work 之前得出的哪些事实仍然有效，哪些必须重查，哪些已经无法判断？** 它不重新实现 Git，也不替代工作区扫描；它把「事实」做成可追溯、可失效、可复核的版本图，并在事实进入上下文或进入未执行决策之前做结构门控。
>
> 阅读前提：本模块的版本锚点来自 14「工作区与环境」的 `RevisionStamp`/`WorkspaceRevision`，证据与来源来自 15「回执与证据」的 `SourceAnchor`/`EvidenceManifest`。本文只定义事实层的语义、存储、失效算法和与相邻模块的接口，不重复实现工作区哈希。

## 职责与边界

| 类别 | 内容 |
|---|---|
| 负责 | 记录 Work 内的事实/判断（claim）及其版本、来源、依赖边、适用版本、置信度、冲突；维护 `Current / Historical / Unknown` 三态；消费工作区版本与变更事件，做**语义失效**（局部失效、闭包传播、早停、剪枝）；把事实与被引用但尚未执行的决策/计划关联起来；在注入上下文与执行决策前做门控；安排重检并控制重检成本。 |
| 不负责 | 原始证据的采集、截断、脱敏与存储（15 receipt-evidence）；检索候选的召回与排序（memory-rag）；验收结论本身（acceptance-gate）；工作区隔离、Git/内容树/环境实现的扫描与哈希（14 workspace-environment）；权限策略（permissions）；UI 呈现。 |
| 不负责 | 做通用图数据库、向量库、事件溯源全量会话、模型训练；也不把「事实图」做成跨 Work 的全局知识库。事实默认属于某个 Work。 |

**边界不变量（实现时必须保持）：**

- **F1 无版本不当前**：任何 `Current` 事实必须能解析到一个完整的 `WorkspaceVersion`（由 14 的 `RevisionStamp` + 模型状态 + 事实作用域组成）。锚点缺失、覆盖不足或版本不可比较时，只能是 `Unknown`，不能默认 `Current`。
- **F2 只追加不抹除**：失效写 `valid_to`/`superseded_at` 与失效事件，不删除旧版本；`Historical` 永远可回放。压缩只能折叠事件与冗余快照，不能丢掉被决策引用的版本。
- **F3 未知必须可见**：`Unknown` 事实不得被静默丢弃；进入上下文时要么显示为「未知」，要么由 `ForceReRead` 触发重检，不能伪装成「没有这条事实」。
- **F4 冲突不静默覆盖**：同一 subject/predicate/scope 出现不相容值时生成 `ConflictSet`；冲突未解决前该事实不得作为 `Current` 注入，除非以显式「有争议」标注。
- **F5 决策引用版本而非文本**：未执行决策/计划引用 `(fact_id, version)`，不能引用「最新事实」或复制一段事实文本；事实变化后决策进入 `NeedsReview`，不自动改写成新事实。
- **F6 版本只有一个来源**：事实层不自己跑 `git status`、不自己算工作区 Merkle、不自己读环境；它只消费 14 的 `RevisionStamp`/`WorkspaceChangeEvent`。P0 的兼容适配器也只是临时实现同一接口，14 落地后删除。
- **F7 存储字节稳定**：所有落盘、发给模型、进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`），并使用 BTreeMap/稳定排序；禁止直接 `serde_json` 序列化。
- **F8 Worker 不能直接写事实**：Worker 只能提交 `FactCandidate`，由协调侧按证据、锚点、权限、冲突规则晋升；Worker 的局部 scratch 事实不能进入共享事实图。
- **F9 预算内重检**：重检有每次 Work 与每个决策的硬预算；预算耗尽时事实进入 `Unknown{BudgetExhausted}` 或决策进入 `NeedsReview`，不能默认「应该没变」。
- **F10 跨 Work 需授权**：事实默认 Work 私有；跨 Work 复用必须显式 `FactGrant`，过期/撤销后立即不可见。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 编号 | 想法 | 来源 | 原文/依据 | 本模块如何落实 |
|---|---|---|---|---|
| U1 | 事实应当像版本控制一样复用，而不是每轮重新建立 | 用户 | `Kiana_Work_设计想法总览.md` L18 | D1 追加式事实日志；D4 事实适用版本；D9 重检调度 |
| U2 | 每个事实/判断要记录依赖、适用版本、当前/历史/未知、冲突、置信度 | 用户 | 总览 L44、L49 | D2 三层节点；D3 三态与双时间；D10 冲突与置信度 |
| U3 | 来源观察、工具观察应形成依赖事实，再关联到尚未执行的决策 | 用户 | 总览 L48-49 | D2 决策节点；D8 决策状态机与执行前检查 |
| U4 | Git commit 不完整：未提交内容、新文件、搜索范围、配置、环境也参与事实有效性 | 用户 | 总览 L49 | D4 采用 14 的完整 `RevisionStamp`，不把 commit 当版本；D5 依赖类型覆盖配置/环境/搜索范围 |
| U5 | 只失效相关事实，不要一有变化就全部重来 | 用户 | 总览 L49 | D6 反向索引 + 闭包 + 早停 + 剪枝 |
| U6 | 旧建议在执行前要再看是否仍然有效 | 用户 | 总览 L49 | D8 决策 `NeedsReview` 与 preflight；D7 注入门控 |
| U7 | 需要决定重检时机、哪些变化可忽略、外部资料何时过期 | 用户 | 总览 L58 | D9 触发/成本/预算；D13 外部 ETag/304/410/TTL |
| U8 | 用同一 DeepSeek、同一快照、同一套验收做三臂消融，并提供确定性测试 | 用户 | 总览 L63 | 「验证与评测」中的 3 臂与确定性测试；D9/D10 的可证伪指标 |
| U9 | Work 要能回答「现在有效的事实」，而不只是「当时做过什么」 | 用户 | 总览 L44 | D3 三态快照；D7 上下文准入 |
| R1 | 追加式事件日志 + 双时间轴：世界时间与记录时间分离 | 调研新增 | [18][17] | D1/D3 |
| R2 | Observation / Claim / Decision 三层，避免把计划当事实 | 调研新增 | [1][18][24][32] | D2 |
| R3 | 内容选择器/范围哈希：同一文件不同区域可独立失效 | 调研新增 | [14][24] | D2/D5/D6 |
| R4 | 统一版本应是「工作区+环境+模型+事实作用域」的复合，而不是单一 commit | 调研新增 | [9][10][22][23] | D4 |
| R5 | 依赖由工具包装层自动捕获，模型自报依赖只能标记为「声明」 | 调研新增 | [9][10][11][14] | D5 |
| R6 | 反向依赖闭包 + 内容未变的早停（early cutoff） | 调研新增 | [9][10][11][31] | D6 |
| R7 | 上下文准入的 Admit/Annotate/Suppress/ForceReRead 四动作 | 调研新增 | [23][24] | D7 |
| R8 | 决策是独立状态机，事实失效只让它 `NeedsReview`，不自动改写 | 调研新增 | [1][24][33] | D8 |
| R9 | 重检分级与耐久度（durability），便宜检查优先 | 调研新增 | [10][16][17] | D9 |
| R10 | 冲突集合、类别优先级、来源可靠性，而不是 last-writer-wins | 调研新增 | [18][44][49][52] | D10 |
| R11 | Worker 只提交候选事实，协调侧晋升；共享事实去重/隔离 | 调研新增 | [22][32][33][34][46] | D11 |
| R12 | 跨 Work 事实复用的显式授权与 epoch 撤销 | 调研新增 | [1][6][27][28] | D12 |
| R13 | 外部资料用条件请求、304、410、TTL 与内容摘要做锚点 | 调研新增 | [16][17][53] | D13 |
| R14 | 模型/提示/工具版本也是事实依赖；模型升级后推断类事实降级 | 调研新增 | [36][37][38][39][48][52] | D14 |
| R15 | 追加日志的压缩、保留、迁移与 `kiana-json` 字节稳定 | 工程新增 | [2][3][4][14] | D15 |
| R16 | 被污染/越权来源的事实要隔离，不能仅靠置信度 | 调研新增 | [46][47][45] | D7/D10/D11 |
| R17 | 评测要有陈旧注入率、无谓重检率、决策重绑率等过程指标 | 调研新增 | [22][23][25][26][27][28] | 「验证与评测」 |

**用户没提、但设计必须补的：** 追加日志的崩溃恢复与压缩（D1/D15）、双时间只保留两轴而不做任意 time travel（D3）、`deps_complete` 的保守兜底（D5）、冲突的显式集合（D10）、跨 Work 权限（D12）、外部资源的条件请求（D13）、模型漂移（D14）、以及可执行的评测门禁（验证与评测）。这些不是对用户想法的改写，而是把它做成可落地系统的必要条件。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 关键做法 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Bazel Skyframe [9][55] | 通过 `env.getValue` 动态登记依赖；失效沿反向传递闭包自底向上；重算前可做 change pruning；节点值在重算完成前不发布（all-or-nothing）。 | 反向闭包、早停、动态依赖、未登记依赖的失败模式。 | Kiana 不能像构建系统那样声明全部输入；shell、动态加载、网络读取都会形成未登记依赖。 |
| Salsa [10] | 全局 revision；按 durability 记录变化 revision；低耐久输入变化时，只依赖高耐久输入的函数无需逐边遍历；输出未变时 backdating。 | revision 单调递增、耐久度分级、输出未变不向下传播。 | 查询是纯函数、数据库在进程内；Kiana 的事实依赖外部可变文件与模型，不能假设可重算且无副作用。 |
| rustc incremental [11] | DepNode 指纹、red-green 标记、查询 DAG，输入未变时跳过重算。 | 指纹比较、红绿重检、只重算受影响查询。 | 编译器查询图封闭且由编译器自动记录；Kiana 的 Work 事实没有这种封闭查询图。 |
| Turborepo [12] | `global hash` + `task hash` 两级；包级输入表；任一输入变化即缓存 miss；支持 `--filter` 只跑受影响任务。 | 非文件输入（配置、环境、依赖版本）进入指纹；全局与局部两级。 | 任务图是显式声明的；没有「事实真假」「冲突」「决策」概念。 |
| dbt `state:modified` [13] | 用 `--state`/`DBT_ENGINE_STATE` 指定的 manifest 做节点级比较；`state:modified` 有 body/configs/relation/macros 等子选择器；支持 defer。 | 节点级比较、按变更类别选择子集、旧 manifest 作为基线。 | 基线 manifest 不必然是「上次成功运行」；只适用于 SQL 模型 DAG，不是通用事实。 |
| Cursor 代码库索引 [14] | Merkle 树逐文件哈希增量同步；embedding 按 chunk 内容缓存复用；content proofs；指标是 time-to-first-query。 | 内容寻址、逐文件/逐 chunk 复用、索引与查询分离。 | 只是代码索引，不判断语义事实是否仍然为真，也没有决策门控。 |
| Sourcegraph SCIP [15] | SCIP 代码索引格式；后端按变更文件增量重建索引，而不是每个 commit 全量重建。 | 按变更范围重建索引、索引可重建、语言无关的索引格式。 | 依赖每语言 indexer；索引正确性不等于业务事实正确性；不绑定事实有效期。 |
| Kubernetes watch [16] | `resourceVersion` 游标、watch 事件、410 Gone 后重新 list；etcd 默认保留约 5 分钟变更（可配置）。 | 事件 + 全量重列兜底；版本游标不可假设永久有效。 | 资源是声明式的，冲突靠 spec/status 与控制器解决；没有「事实真假」与语义失效。 |
| XTDB [17] | 每表双时间轴；系统时间由数据库维护，valid time 是真实世界有效区间；默认 system-time 最佳已知 + valid-time as-of-now；纠错关闭旧 system-time 区间并新增版本。 | 双时间、软关闭、历史可查、默认视图语义。 | 数据库行有明确事务边界；Kiana 的事实来自不可控的工具/外部读取，valid time 常常只能估。 |
| Graphiti / Zep [18] | `EntityEdge` = fact + episodes + valid_at/invalid_at + created_at/expired_at；矛盾时软失效旧边，不删行；LLM 补时间戳，缺 reference time 就留空。 | 事实最小单元、证据 id、双时间、软失效、缺时间不伪装 now。 | LLM 抽取的实体/关系图，无工作区内容哈希；图数据库依赖重。 |
| Mem0 [19] | V3 主路径 ADD-only 抽取；UUID 映射防模型编造 id；保留完整 history 与 linked_memory_ids。 | 只追加、历史可查、防模型伪造 id、证据关联。 | 面向对话记忆，更新/去重依赖 LLM 判断；没有 workspace 版本与依赖闭包。 |
| Letta memory blocks [20] | block 由 label/description/value/limit 组成，可多 agent 共享；整体替换式 LWW；可 read_only。 | block 粒度、共享/只读、字符预算。 | 未见版本历史与来源锚点（推断）；LWW 会丢旧值，不适合事实审计。 |
| LangGraph checkpoints [21] | thread/checkpoint/time travel；状态快照可回放。 | 快照与回放、按 thread 隔离。 | 保存的是 agent 状态，不是事实真值；回放不等于事实仍有效。 |
| Concord [24] | source-bound context block（anchor、observed version、selector/range）、双向索引、update/annotate/suppress、事务式提交/回滚。 | 来源绑定、selector/range、准入动作、事务边界。 | 关注整个上下文的 incoherence，不是事实级依赖图；没有工作区 Merkle/模型状态。 |
| TRACE [23] | 把重入建模为 memory admission；state epoch + source receipts；有界 Return View；显式失效规则。 | epoch、回执、准入、有界返回。 | 多 agent 记忆治理，不是编码 Work 的事实版本图；没有决策 preflight。 |
| SWE-bench+ [22] | 用真实仓库快照评测；发现 solution leakage 等问题。 | 固定快照、可复现评测、防止泄漏。 | 静态 benchmark，不测「运行中工作区变化」；不能替代本模块评测。 |
| GraphRAG / LazyGraphRAG [50] | 图索引 + 社区摘要；LazyGraphRAG 把索引成本降到与向量 RAG 同量级、约为全量 GraphRAG 的 0.1%。 | 图结构适合多跳关系；按需展开控制成本。 | 检索质量优化，不解决来源失效与冲突；图索引本身也会过期。 |
| Build Systems à la Carte [55] / Shake [56] | 形式化 rebuild 策略；Shake 的动态依赖、early cutoff、`strace` 追踪；Make 的 mtime 可被欺骗。 | 动态依赖、early cutoff、不要只用 mtime。 | 构建系统假设可重跑且输出可比较；事实往往不能重跑（外部世界已变）。 |
| Provenance Semirings [57] | 用半环注解记录 why/how provenance，支持不完整/概率数据库。 | 来源链、置信度可组合、审计。 | 形式化成本高；Kiana v1 只需有限 provenance 枚举，不做完整半环。 |

**共同模式：** ① 内容寻址的版本 + 逐节点/逐文件指纹；② 反向依赖闭包 + 未变早停；③ 软失效 + 旧版本保留；④ 上下文准入（注入/标注/抑制）；⑤ 外部资源的条件请求与 TTL。**共同空白：** 没有一个系统同时覆盖「代码工作区 + 外部资料 + 配置/环境 + 模型版本 + 未执行决策」，也没有公开 benchmark 直接测「事实级增量失效」；这决定了本模块必须自己定义确定性测试与消融指标，而不能只引用构建系统或记忆系统的结论。

## 研究证据（支持 / 反面，分开列）

### 支持

| 结论 | 来源 | 证据强度 | 对设计的含义 |
|---|---|---|---|
| 细粒度输入追踪能显著减少重算，且必须覆盖非文件输入 | [9][10][11][12][13] | 强（构建系统，机制级） | 采用依赖键 + 反向闭包；配置/环境/工具版本进入指纹。 |
| 全局版本 + 局部内容哈希/节点指纹是可行组合 | [12][13][14] | 中强 | `WorkspaceVersion` 用 14 的全局 revision + 逐依赖 selector 摘要。 |
| 旧值保留、软失效、双时间能支持审计与按当时知识回放 | [17][18] | 中（数据库/知识图谱） | 采用 `valid_from/valid_to` + `recorded_at/superseded_at`，不删除。 |
| 依赖图上的反向传播与 early cutoff 能避免无关重算 | [9][10][11][31] | 强（构建/编译器） | 失效只走候选集，内容摘要相同即停止。 |
| 上下文块应绑定来源版本与 selector/range，并提供准入动作 | [23][24] | 中（新近系统论文） | `ObservationRef` + `Admission` 四动作。 |
| 仓库/工作区状态会直接改变代码任务结果，静态快照不足以代表运行中状态 | [22][23][26] | 中强 | 事实版本必须含 dirty/untracked/搜索范围；不能只用 commit。 |
| 长上下文、压缩、交接会损失关键事实 | [25][26][27][28][29][30][40][41] | 强（多篇评测） | 事实图承担「可重取索引」，不把压缩摘要当唯一事实源。 |
| 对话记忆系统在知识更新上明显退化 | [19][20][25] | 中 | 不能把 memory-rag 的召回当事实有效性；事实层独立判断。 |
| 冲突与记忆污染是真实攻击面 | [44][46][47] | 中强 | 冲突集合 + 来源信任 + 隔离；不能只靠置信度。 |
| 模型会漂移、非确定、会编造，且自评不可靠 | [36][37][38][39][48][52] | 强 | 模型版本入依赖；模型重答不能当验证；置信度只作排序。 |
| 图检索与按需展开在多跳任务上有价值，但索引成本需控制 | [50][31] | 中 | 事实图按需展开邻居，不做全量图计算；注入有预算。 |
| Kiana 当前的 Work/上下文/存储已经具备承载事实图的骨架，但缺事实/版本/决策节点 | [1][2][3][4][5][8] | 强（本地代码） | 在 `kiana-session` 内增量落地，复用 durable store 与 Work 账本。 |

### 反面

| 反面证据/限制 | 来源 | 对设计的含义 |
|---|---|---|
| 构建系统的「依赖可声明、结果可重算」假设在 Kiana 不成立：shell 直接读文件系统会形成未登记依赖，Bazel 明确说这会导致错误增量结果。 | [9][10][11][55][56] | 不能照搬构建缓存；必须记录 `deps_complete`，对不可观测 shell 采用保守 `Workspace` 依赖或 `Unknown`。 |
| 记忆系统的更新/去重依赖 LLM，可能漏更新或误删；Letta 的 LWW 还会丢旧值。 | [19][20][25] | 事实层不把 LLM 抽取当权威；ADD-only + 显式失效；旧版本保留。 |
| LLM 自评/自纠正/置信度不可靠；白盒与黑盒 AUROC 差距并不大（0.605 vs 0.522）。 | [42][43][52] | 不能用「再问模型一次」作为验证；置信度只作排序/标注，不作 `Current` 的充分条件。 |
| 更多 agent、更长上下文并不总是更好；压缩/摘要会造成事实损失。 | [29][30][34][40][41] | 不通过加 agent 解决事实问题；事实图只注入必要子集，并保留可重取指针。 |
| 冲突/污染无法靠单一置信度阈值解决。 | [44][46][47] | 冲突集合、来源类别、权限与隔离共同决定准入。 |
| 现有编码 benchmark 不覆盖「运行中工作区变化」与「事实失效」；SWE-bench+ 还暴露泄漏问题。 | [22][23][25] | 必须自建变更注入评测；不能拿 SWE-bench 分数替代本模块验收。 |
| 双时间/图模型带来复杂度和存储成本；XTDB/Graphiti 都依赖专门存储与事务。 | [17][18] | v1 只保留两轴、有限查询；复用现有 durable store，不引入图数据库。 |
| 索引/缓存本身会过期；代码索引需要随代码变化增量重建。 | [14][15][26] | 事实版本必须能与索引版本比较；索引重建不能自动证明事实为真。 |
| 模型升级会让同一提示产生不同结果；reproducible builds 的经验不能直接迁移到模型。 | [37][38][39][48] | 模型/提示/工具版本进入 `ModelState`；推断类事实在升级后降级。 |
| 多智能体交接会丢隐式决策，且成本更高。 | [27][34][51] | 事实与决策在 Work 内集中管理；worker 只提交候选，不各自维护事实副本。 |

**证据如何使用：** 构建系统/数据库的证据支持**机制**（反向闭包、早停、双时间、条件请求），不直接支持「事实级失效一定提升编码任务」；记忆/上下文论文支持**问题存在**（陈旧、丢失、冲突），但其具体系统不能直接复用。因此本模块把机制做成可测试的工程约束，并用第 10 节的消融来验证收益；没有直接证据的部分明确标为假设，不用引用伪装成结论。

## 设计决策（D1, D2...）

### D1 事实账本独立存放，复用同一 durable store 与 owner lease

**决策：** 在 `DurableSessionStore` 中新增独立文档 `kiana.fact_graph`（`DocDefinition::new("kiana.fact_graph", 1, DocumentSemantics::SESSION)`），初始值 `{"version":1,"nextFactSeq":1,"nextDecisionSeq":1,"nextConflictSeq":1,"nextGrantSeq":1,"facts":{},"decisions":{},"conflicts":{},"grants":{},"events":[],"compactedThrough":null}`。事实图只通过 `Tx` 追加事件并更新当前快照；`kiana.work_records` 的 v2 结构不改，Work 记录只保存 `fact_graph_watermark`（可选）用于定位。事实图的 owner 与会话 owner 相同，沿用现有 `owner.json` + flock 的单写者语义。

**理由：** ① 事实/决策是 Work 的核心状态，必须与 Work 同生命周期、可恢复；② 复用现有 durable store 的原子 `Tx`、owner lease、JSONL 与迁移机制，避免第二个存储/daemon；③ 独立命名空间避免把 `WORK_RECORD_VERSION=1` 的 Work 记录结构频繁升版，也避免事实图膨胀影响 Work 列表读取；④ 追加事件 + 当前快照可以在加载时重建，崩溃后不会出现「Work 在、事实丢」。

**依据：** [1] Work 领域模型；[3] `DurableSessionStore`/`Tx`/owner lease；[4] `kiana.work_records` 的 per-session 文档模式。

**反面证据与应对：** 追加日志会增长、写放大、文档过大。应对：D15 的压缩（保留快照 + 最近 K 条事件 + 被引用版本）；单 Work 事实数超过阈值（默认 20,000 条版本）时按 Work 分片为 `kiana.fact_graph.<work_uid>`，接口不变；写入只在事实产生/失效/决策变更时发生，不按 token 或轮次写。文档级并发只允许 owner 写，读走快照。若 durable store 的单文档大小限制低于预期，P1 改为「每 Work 一文档 + 全局索引文档」，仍不引入外部数据库。

**被否决的备选：** ① 只放内存（崩溃丢失、无法审计）；② 塞进 `kiana.work_records`（Work 记录升版、列表读取被大事实拖慢、耦合）；③ 新建 SQLite/图数据库（新依赖、运维、与单线程 LocalSet 的阻塞风险）；④ 每事实一个文件（文件数爆炸、事务困难）。

### D2 三层节点：Observation / Claim / Decision

**决策：** 事实图只有三类节点：`Observation`（一次工具/来源观察，含来源 id、selector/range、内容摘要、锚点、捕获状态、信任级别）、`Claim`（原子命题：subject + predicate + value + scope，附文本渲染）、`Decision`（选定的行动/计划，引用若干 `(fact_id, version)`）。`Claim` 的版本化记录叫 `FactVersion`；只有 `Claim` 参与三态与失效，`Observation` 参与来源校验，`Decision` 参与 `NeedsReview` 状态机。`FactVersion` 不直接存「计划文本」；计划只能是 `Decision`。

**理由：** ① 把「看到了什么」「由此判断什么」「决定做什么」分开，避免把计划/建议当事实；② 事实失效时能精确地只让相关决策复核，而不是重写整个计划；③ 与 15 的 `EvidenceManifest`/`Claim` 和 03 的 `DecisionRef` 有清晰映射；④ 用户明确要求事实→未执行决策的引用（U3/U6）。

**依据：** [1] Work 模型中的 decision/acceptance 分离；[18] Graphiti 的 fact + episodes；[24] Concord 的 source-bound block；[32] ACE 的结构化 context；[33] MAST 的计划/协调失败分类。

**反面证据与应对：** 三层建模和原子命题抽取有成本，LLM 抽取可能出错。应对：只对「会被决策引用」的内容建 claim，不为每句话建节点；抽取走模板/工具结果结构化，模型只做受约束的补全；每条 claim 必须带来源与 selector，抽不出来的降为 `Assumption` 或 `Unknown`，不能凭空 `Current`；每条 claim 的文本与结构化字段都存，便于人工核对。三层不是三套存储，仍在同一文档中。

**被否决的备选：** ① 扁平事实表（丢失决策关联，失效时无法定位计划）；② 直接把对话/工具输出当日志（无结构、无法局部失效）；③ 把决策当事实（正是 U6 要避免的「旧建议被当成现状」）。

### D3 双时间轴 + 三态 + 软失效，绝不覆盖

**决策：** 每个 `FactVersion` 同时记录两轴：世界/工作区时间 `valid_from_ms`、`valid_to_ms`（事实对哪个版本/真实时间有效）与记录时间 `recorded_at_ms`、`superseded_at_ms`（账本何时得知/关闭）。状态由证据与锚点计算：

```text
Current     = 锚点完整且校验通过 ∧ 无未解决冲突 ∧ 未过期 ∧ deps_complete=Complete
Historical  = 已被新版本/显式失效关闭，valid_to 已知（或可回放为「当时有效」）
Unknown     = 缺锚点/覆盖不足/捕获 Opaque/冲突未解/外部过期/预算耗尽/模型变更/未验证/事件缺口
```

失效只追加 `FactInvalidated`/`FactSuperseded` 事件并写 `valid_to`/`superseded_at`，不删除旧行；新版本通过 `supersedes` 指向旧版本。`valid_to` 在无法确定真实失效时刻时写「观察到变化的时刻」并标记 `valid_to_estimated=true`，不伪造成精确时间。**不做**任意时间点 time-travel 查询；v1 只支持「当前快照」「按 fact_id 取历史版本」「按决策的 basis version 回放」三种。

**理由：** ① 事实会因外部世界变化而失效，而账本只能在观察到时关闭它；两轴分离才能区分「事实何时不真」与「我何时知道」；② 旧决策需要按当时知识回放，不能因为今天失效就改写历史；③ 用户明确要求「当前/历史/未知」三态；④ 软失效保留审计与冲突解决依据。

**依据：** [17] XTDB 双时间与默认视图；[18] Graphiti `valid_at/invalid_at` 与 `created_at/expired_at` 的区分及软失效；[16] K8s 的版本游标/重列；[25] LongMemEval 的知识更新退化；[10] Salsa 的 revision 语义。

**反面证据与应对：** 双时间复杂、valid time 常常不可知、存储翻倍。应对：只保留两轴与有限查询；`valid_to` 允许 estimated；读取默认「当前」；历史仅在决策回放/审计时按 id 取；不建时间索引（按 `recorded_at` 排序的 BTreeMap 足够）。Graphiti 在缺 reference time 时留空而不是默认 now，本模块同样不默认 now。

**被否决的备选：** ① 覆盖/删除旧值（丢审计、无法回放）；② 单一时间戳（无法区分外部失效与记录时间）；③ 布尔 `valid`（无法表达未知/历史）；④ 完整事件溯源 + 任意 time travel（复杂度和成本过高，v1 不需要）。

### D4 事实适用版本 = 14 的 `RevisionStamp` + 模型状态 + 事实作用域

**决策：** 定义

```text
WorkspaceVersion {
  stamp: RevisionStamp,       // 14：workspace revision（per-root Git HEAD/index/worktree/untracked/ignored-declared、内容树 Merkle、search_scope_digest、behavior_config_digest、EnvironmentId/toolchain）
  model: ModelState,         // provider/model id、解码参数、prompt_digest、tool_schema_digest
  scope: FactScope,          // work_uid、根集合、主题域、允许的跨 Work grant
}
WorkspaceVersionId = sha256("kiana.fact.version.v1\0" || kiana_json::stringify(kiana_json::sort_js_keys(...)))
```

捕获时机：Work 开始/结束、每次证据落盘、每次决策 preflight、每次外部重检、每次显式「刷新事实」。只接受 14 的 Verify 级结果；Hint/Probe 只能作为变更提示，不能作为权威版本。若 14 的覆盖率不足（`Coverage` 标记缺口）或拿不到某一根，`WorkspaceVersion` 记为 `Unknown{AnchorIncomplete}`，相关事实不能 `Current`。**不把模型/提示写进工作区 digest**，它们是独立字段；否则模型升级会被误报成工作区变化。

**理由：** ① 用户说 commit 不完整（U4），14 已经把 dirty/untracked/内容树/搜索范围/行为配置/环境纳入 `WorkspaceRevision`，事实层必须复用而不是再算一套；② 同一工作区在不同模型/提示下可能得出不同事实，模型状态必须可比；③ 事实作用域（哪些根、哪些主题、是否跨 Work）决定版本可比较性；④ 一个 `WorkspaceVersionId` 让注入、决策、回执都能引用同一版本。

**依据：** [9][10] 版本/指纹与输入完整性；[14] 内容寻址索引；[24] source-bound selector/range；[22][23] 工作区状态影响结果；[25] 知识随时间更新；本地 14 的 `RevisionStamp`/`WorkspaceRevision`/`EnvironmentId` 设计。

**反面证据与应对：** 与 14 强耦合、计算慢、版本抖动。应对：只在边界/证据/预检捕获，不在每个 token 捕获；14 已提供 Hint/Probe/Verify 三级，事实层用 Verify 结果并缓存；版本抖动通过「内容摘要相同则复用上一个 id」抑制；14 不可用时显式 `Unknown`，不退回 `git:<sha>+dirty` 冒充完整版本（当前 `work_lifecycle.rs:626-652` 正是这种不完整实现，见第 9 节）。如果 14 的某些字段（如 ignored-declared）对某事实不适用，依赖键里不引用即可，不要求所有事实都依赖全部字段。

**被否决的备选：** ① 只用 commit（漏 dirty/untracked/config/env）；② 事实层自己算一套 Git/Merkle（重复且会与 14 不一致）；③ 用 mtime（可被欺骗，Shake/Make 的证据）；④ 把模型也塞进工作区 revision（模型升级导致全量失效）；⑤ 每次模型调用都重算版本（成本不可接受）。

### D5 依赖捕获：工具包装层自动记录，模型自报只作「声明」，不可观测输入必须保守降级

**决策：** 每个 `FactVersion` 保存 `dependencies: Vec<Dependency>`，依赖键至少包括：

```text
File { root, path, selector, content_digest }      // selector: whole/byte-range/lines/symbol/glob
Dir { root, path, scope_digest }
Command { argv_sha256, cwd, env_digest, output_digest }
Config { key, value_digest }
Env { name, value_digest }
Search { root, scope_digest, query_sha256 }
External { source, revision, etag, content_digest, ttl_ms }
Model { provider, model, prompt_digest, tool_schema_digest }
Tool { name, version }
Workspace { revision }                              // 保守全域依赖
Fact { fact_id, version }                           // 事实间依赖
```

工具包装层（读文件、grep、shell、测试、web_fetch、MCP）在返回结果时自动生成 `Observation` 与依赖；模型自己声明的依赖存为 `asserted_by=Model`，永远不能把 `deps_complete` 置为 `Complete`。规则：① 读取带范围的结果必须记录 selector/range，不能只记文件路径；② 「没有匹配」「文件不存在」是负依赖，必须记录查询范围，否则删除文件不会触发失效；③ 枚举类结果（glob/grep/list）记录目录范围摘要；④ shell 无法观测内部读写了哪些文件时，除已知命令参数外追加 `Workspace{revision}` 保守依赖，或把事实标为 `deps_complete=Partial/Unknown`；⑤ 15 的 `CaptureStatus` 为 `Truncated/Partial/Opaque` 时，对应事实的 `deps_complete` 不得为 `Complete`；⑥ 路径统一规范化（根 + 相对路径），symlink 解析到真实路径并记录，避免别名漏失效。

**理由：** ① 局部失效的前提是知道「这条事实读了什么」；工具包装层是唯一能可靠记录的实际读取点，模型自报不可信；② 用户明确要求未提交/新文件/搜索范围/配置/环境参与（U4），这些只有工具层能捕获；③ 构建系统的教训是未登记依赖会导致错误增量结果（Bazel 的 unregistered dependency），所以不可观测时必须保守；④ 负依赖与枚举范围是「不存在」类事实的关键，否则删除/新增文件不会失效。

**依据：** [9][10][11] 动态依赖与未登记依赖的失败模式；[14] 内容寻址索引；[24] selector/range；[22] 工作区状态；本地 `WorkEvidence` 只有 `args_sha256/output_sha256`（`subagent/work.rs:379`），没有 selector/range/依赖，是当前缺口。

**反面证据与应对：** 捕获有成本、会漏（sandbox 目前只有限制，没有 strace/fanotify 文件访问审计，见第 9 节）、shell 不透明、模型可能伪造。应对：只对「会产生事实」的工具调用捕获，不对每次读都建事实；依赖键做去重与摘要缓存；对 shell 采用保守 `Workspace` 或 `Unknown`；在 sandbox 增加可选审计（strace/fanotify）作为 P2 增强，不作为 v1 前提；测试覆盖负依赖、范围重叠、symlink。`deps_complete` 是显式枚举，不是布尔，便于 UI 显示「为什么这条事实可能不完整」。

**被否决的备选：** ① 只信模型自报依赖（会漏、会编）；② v1 给所有 shell 调用做系统调用审计（跨平台/权限/性能成本过高）；③ 所有事实都依赖整个 Workspace（等于全量失效，违背 U5）；④ 只用 mtime（可被欺骗，且不覆盖 untracked/config/env）。

### D6 失效算法：反向索引 → 候选 → 重叠判定 → 闭包 → 早停/剪枝

**决策：** 内存中维护 `DepKey -> BTreeSet<FactId>` 反向索引（按 key 类型分桶），持久化时由 `FactVersion.dependencies` 重建。处理一次变更：

```text
1. 从 14 的 WorkspaceChangeEvent 或边界 Verify 得到 ChangeSet
   （classes、changed roots、changed paths、coverage；事件只是提示，不能假设无事件=无变化）。
2. 候选 = 精确 key 命中 ∪ 前缀/范围重叠（File/Dir/Glob/Search/Command/Config/Env/External/Model/Tool/Workspace）。
3. 对候选按 FactVersion 过滤：
   - 已是 Historical/Unknown 的跳过，除非被当前决策引用；
   - deps_complete != Complete → Unknown{CaptureOpaque}（不猜）；
   - 变更与该事实的 selector/范围无重叠 → 保留 Current；
   - 重新计算该事实各依赖的当前摘要；全部等于记录值 → 保留 Current（early cutoff）；
   - 否则追加 FactInvalidated(reason=changed deps)，状态置 Unknown 或 Historical（若已知被替代）。
4. 沿 Fact→Fact、Fact→Decision 的反向边做 BFS，只传播到「依赖该版本」的节点；
   决策只进入 NeedsReview，不自动改写。
5. 记录 InvalidationReport（候选数、命中数、早停数、Unknown 数、耗时、预算消耗）。
```

变更事件不做全量信任：14 的 D12 明确事件只报告、不做语义失效；事件丢失、合并、乱序时，边界 `RevisionView.verify` 必须兜底。`ChangeSet` 的路径列表用于精确匹配；只有 class 没有路径（如环境/配置）时按 key 类型命中。跨 Work 的事实不参与本 Work 的闭包，除非有 grant。

**理由：** ① 用户要求只失效相关事实（U5）；② 反向索引把「全表扫描」降为「候选集」；③ 早停避免「文件变了但相关片段没变」的无效重检；④ 闭包保证依赖链上的决策被复核；⑤ 14 的事件不可靠时仍有边界校验兜底。

**依据：** [9][10][11] 反向闭包/change pruning/early cutoff；[12][13] 受影响子集；[18] 软失效；[31] 状态/记忆的局部更新；本地 14 的 `WorkspaceChangeEvent` 与 `RevisionStamp`。

**反面证据与应对：** 漏依赖导致假阴性（最危险）、保守 `Workspace` 依赖导致假阳性、闭包爆炸、路径别名/大小写/符号链接导致匹配错误。应对：`deps_complete` 不完整时直接 `Unknown` 而不是 `Current`；对高影响事实（被决策引用、涉及写入/删除）强制 preflight 重验；反向索引按根/路径前缀分桶，闭包设最大节点数与时间预算（默认 5,000 节点/200ms），超限则把剩余候选标 `Unknown{BudgetExhausted}` 并记录；路径规范化统一由 14 提供；评测中单独测 invalidation precision/recall。

**被否决的备选：** ① 一有变化全标 stale（违背 U5、成本高）；② 只依赖事件、不做边界校验（事件丢失会假 Current）；③ 每次重新哈希所有事实（O(N) 且慢）；④ 不做闭包、只失效直接事实（决策会拿旧事实继续执行）。

### D7 上下文准入：Admit / Annotate / Suppress / ForceReRead

**决策：** 事实进入模型上下文前必须过 `AdmissionEngine`，输出四动作之一：

- `Admit`：`Current`、锚点完整、无未解决冲突、在预算内；按信任级别注入。
- `Annotate`：可用但不确定/有争议/来自不可信来源/`Historical` 但被显式要求参考；注入时带 `state`、`as_of`、`source`、`conflict` 标记，明确「不是当前事实」。
- `Suppress`：越权、无 grant、来源被隔离、明显过期且无重检预算；不注入，但在 `AdmissionReport` 中计数并说明原因。
- `ForceReRead`：事实被决策引用但状态 `Unknown`/`Historical`，或有高影响变更；先触发重检，重检失败则 `Unknown` 并阻止依赖它的执行。

判定顺序（先硬后软）：权限/隔离 → 锚点完整性 → 冲突 → 有效期/外部 TTL → `deps_complete` → 置信度/来源类别 → 预算。默认策略：`Unknown` 不静默丢弃，注入为「未知」或触发重检；`Historical` 只在用户显式查看历史或决策回放时注入；低置信度 `Assumed` 默认 `Annotate`，不 `Admit` 为事实。

**理由：** ① 防止陈旧/污染事实进入上下文，是 U6 的直接要求；② 四动作比「过滤/不过滤」更细，能区分「不可用」「可用但需标注」「需先重查」；③ 与 Concord 的 update/annotate/suppress 和 TRACE 的 admission 一致；④ 失败关闭（fail-closed）符合 Kiana 的 `WorkFocusRequired`/`ContextScopeUnavailable` 传统。

**依据：** [23][24] 准入/标注/抑制；[16][17] 版本/时效；[18] 软失效；[44] 知识冲突；[46] 记忆污染；[25] 知识更新。

**反面证据与应对：** 过度抑制会让助手「忘事」、频繁 ForceReRead 增加延迟。应对：默认 `Annotate` 而非 `Suppress`；只有权限/隔离/明确过期才 `Suppress`；`ForceReRead` 只对「被决策引用且执行有副作用」的事实启用；阈值可配置并有诊断；每次注入记录 `AdmissionReport` 便于调参；用户显式要求时可 `Annotate` 历史事实。

**被否决的备选：** ① 全部注入并附时间戳（模型未必会看，已有多篇证据）；② 全部交给模型判断（不可靠）；③ 所有 stale 一律丢弃（丢失可用信息，且用户无法知道「不知道」）；④ 低置信度全部抑制（会抑制探索性但有用的事实）。

### D8 决策状态机与执行前 preflight：失效只触发复核，不自动改写

**决策：** `DecisionNode.state ∈ {Proposed, Ready, Executing, Done, NeedsReview, Superseded, Abandoned}`；`basis: Vec<FactBinding>` 固定到 `(fact_id, version, claim_digest)`。决策可带 `plan_ref: Option<PlanRef>` 指向 06 的未执行计划/步骤，`plan_ref` 只是引用，**计划文本不是事实**，其依据仍以 `basis` 为准。规则：① 任一 basis 失效/冲突/Unknown → `NeedsReview`，保留原决策文本与旧 basis，不自动替换成新事实；② 进入 `Executing` 前必须 preflight：重新校验 basis（可重检），全部 `Current` 或用户显式 override 才允许；③ 执行中 basis 变化 → 执行结束后标 `StaleExecution`（新增终止原因），不能静默算成功；④ `Done` 只在验收/证据落盘后进入；⑤ 用户修改事实后，相关决策重新 `Ready` 需显式确认或自动重绑策略（默认不自动重绑）。

**理由：** ① 未执行决策是最大风险点：模型可能基于旧事实给出建议，执行时环境已变；② 自动改写决策会掩盖「当时为什么这么决定」，审计和信任都受损；③ 用户明确要求执行前再看（U6）；④ 与 Work 的 acceptance/decision 分离一致。

**依据：** [1] Work 模型的 decision/acceptance 分离；[24] 事务式提交/回滚；[33] MAST 的计划/协调失败；[25] 知识更新导致旧答案失效。

**反面证据与应对：** 频繁 `NeedsReview` 打断用户、状态机复杂。应对：只对「有外部副作用/写入/高成本」的决策强制 preflight；低风险只读决策可 `Annotate` 后继续；批量 preflight 合并；`NeedsReview` 给出「哪条事实变了、旧值/新值、建议动作」，让用户一次确认；提供 `override` 并记录理由。状态机是有限枚举，禁止用布尔 `executed`。

**被否决的备选：** ① 决策只是文本，不绑定事实（无法知道何时失效）；② 事实失效自动改写决策（静默错误）；③ 所有决策都自动作废（过度反应）；④ 执行前不检查（U6 的直接反例）。

### D9 重检触发、分级成本、预算与耐久度

**决策：** 重检触发：① 决策 preflight / Work 边界（开始、结束、恢复、交付）；② 14 的 `WorkspaceChangeEvent`（仅提示）；③ 外部锚点 TTL 到期；④ 模型/工具/提示版本变化；⑤ 用户显式「刷新」；⑥ 事实最大年龄（默认：仓库事实 30 天、外部事实按源类别 1h–7d、用户偏好类 90 天，均可配置）。重检分三级：

```text
T0 便宜（默认 <50ms）：比较已有摘要/HEAD/etag/stat/版本号；只回答「有没有变」。
T1 中等（<2s）：重算 selector/目录摘要、diff manifest、条件请求；回答「哪一段变了」。
T2 昂贵（>2s）：重跑测试/命令、重新读取大文件、重新调用外部 API；只在 T0/T1 发现变化且事实被决策引用时执行。
```

每次 Work 与每个决策有硬预算：`maxChecks`（默认 200/Work、20/决策）、`maxTokens`（重检消耗的工具输出计 token，默认 20k/Work）、`maxWallMs`（默认 120s/Work）。预算耗尽 → 未重检的事实 `Unknown{BudgetExhausted}`，依赖它的决策 `NeedsReview`；不能默认「应该没变」。耐久度借 Salsa 的思想分 `High/Medium/Low`：高耐久（用户明确设定、只读外部常量）变化时只影响直接依赖；低耐久（工作区文件、模型推断）必须逐依赖检查；**但 `Low` 不等于不检查**，工作区 dirty/untracked 永远按 Low 处理。调度器与 Work 主循环同线程/同一 LocalSet 流程，不新起后台 daemon；重检任务可被 `CancellationToken` 取消；相同 `(fact, version)` 的并发请求合并。

**理由：** ① 重检是成本中心，必须分级、预算化；② 用户要求「重检时机/可忽略变化/外部过期」（U7）；③ Salsa 的 durability 能减少无谓遍历，但 Kiana 的工作区是低耐久输入，不能借耐久度跳过 dirty 检查；④ 单线程事件循环下，禁止无界并发/后台轮询。

**依据：** [10] Salsa durability 与 revision；[16] K8s relist 兜底；[17] XTDB 时间/有效期；[25] 知识更新；[31] 状态记忆的预算化更新。

**反面证据与应对：** 预算太小导致 Unknown 泛滥；预算太大导致成本失控；事件风暴导致重复重检；T2 阻塞事件循环。应对：预算可按 Work 类型配置，默认值经评测校准；T0/T1 优先，T2 仅在必要时；事件去抖/合并（同一 revision 500ms 窗口）；大文件哈希/命令执行走一个有界 blocking 线程池，只传 `PathBuf`/`String`/摘要等 `Send` 数据，结果经 channel 回到 LocalSet，避免 `!Send` 跨线程；重检指标（无谓重检率、Unknown 率、P95 延迟）纳入评测。

**被否决的备选：** ① 每次模型调用前全量重检（成本高、延迟大）；② 永不重检、只信 TTL（会假 Current）；③ 任何变化都重跑测试（T2 滥用）；④ 后台常驻监听 + 自动刷新（单线程约束、资源与权限问题）；⑤ 用模型「回忆」代替重检（不可靠，见 D14）。

### D10 冲突集合、类别优先级与来源可靠性；置信度只作排序

**决策：** 同一 `subject_key`（subject + predicate + scope 规范化）下出现不相容 `value` 时生成 `ConflictSet`，保存双方 `FactBinding`、检测时间、原因（来源冲突/时间冲突/范围冲突/模型推断冲突）。冲突未解决前，相关事实状态为 `Unknown{Conflict}`（不是 `Current`），但两个值都可 `Annotate` 展示。解决方式：① 用户显式裁决；② 类别优先级 + 来源可靠性 + 时间新旧的**建议**，必须记录 `ConflictResolution{winner, reason, by, at}` 后才会出现 `Current`；③ 无法裁决则保持冲突。类别优先级默认：用户在当前 Work 的显式陈述 > 带新鲜锚点的工具观察 > 仓库源码/测试 > 官方外部文档 > 模型推断 > 未验证转述。置信度用有限枚举 `Verified/Observed/Inferred/Assumed/Disputed`，可附 `score: Option<f32>` 仅用于排序/展示；**不能**只凭模型 verbalized confidence 判 `Current`。

**理由：** ① 冲突在真实工程中常见（代码与文档、用户与环境、两个工具结果），last-writer-wins 会静默错；② 类别优先级比单一分数可解释；③ 用户要求「冲突/置信度」；④ 研究表明模型置信度校准有限，不能作为真值判据。

**依据：** [18] Graphiti 的矛盾软失效；[44] 知识冲突分类；[46] 污染/对抗；[49] 真值发现的来源可靠性加权；[52] 置信度校准；[47] 缓存/供应链污染。

**反面证据与应对：** 优先级规则可能错、用户裁决成本高、分数不可比。应对：默认只「建议」不自动裁决；冲突展示双方来源与时间；高风险事实（写入/删除/安全）强制用户确认；规则按类别可配置并有测试；不把 `score` 写进协议的关键判断；跨来源比较用枚举而非数值。

**被否决的备选：** ① last-write-wins（丢历史、静默错）；② 多数投票（来源不等权，Truth Discovery 已指出问题）；③ 最高模型置信度（不可靠）；④ 所有冲突都问用户（成本过高）；⑤ 只保留一个值、不建冲突集（无法审计）。

### D11 Worker 事实候选：只提交、不写入；协调侧晋升

**决策：** Worker 回执新增 `fact_candidates: Vec<FactCandidate>`，每条含 `claim`、`observation`（source/selector/range/内容摘要）、`anchor`（`RevisionStamp` 或 `VersionAnchor`）、`dependencies`、`deps_complete`、`confidence`、`verification`、`ttl`。Worker **不能**直接写 `kiana.fact_graph`；协调侧（Work 主会话）按以下顺序晋升：① 证据存在且 15 的 `EvidenceManifest` 可解析；② 锚点可由 14 验证；③ 权限/隔离通过；④ 与现有事实冲突检测；⑤ 去重（同 subject_key + 同 value + 同 scope 合并证据）；⑥ 通过则 `Admit` 为 `Current` 或 `Observed`，否则存为 `Unknown/Annotate` 并记录原因。Worker 的临时 scratch 事实只在 worker 内，不进入共享图。共享事实被多个 Work 引用时，按 D12 的 grant 与 D10 的冲突规则处理；被隔离来源的候选直接 `Quarantine`。

**理由：** ① Worker 上下文有限、可能被注入或产生幻觉，不能给写权限；② 协调侧持有 Work 级版本与决策，能判断适用性；③ 与 15 的回执/证据模型、08 的 `WorkerReceipt` 对齐；④ 用户要求 PM/回执式的事实传递。

**依据：** [22] SWE-bench+ 的真实仓库/泄漏教训；[32] ACE 的结构化增量；[33] MAST 的验证/协调失败；[34] 多 agent 成本与协调；[46] 污染；本地 `verify.rs` 目前只验哈希、不验版本适用性（`verify_work:137`）。

**反面证据与应对：** 晋升成为瓶颈、验证成本高、worker 有用事实被丢弃。应对：批量晋升、复用已验证锚点；只晋升「会被决策引用或跨轮复用」的事实；worker 可在回执中标注 `local_only`；对低风险只读事实允许 `Observed` 快速通道；晋升失败的原因回传 worker，避免重复尝试；性能预算纳入 D9。

**被否决的备选：** ① Worker 直接写共享事实图（权限/污染/冲突风险）；② 完全不信 worker 事实（丢失 valuable observations）；③ 让 worker 自己维护事实副本（多副本不一致，交接损失，见 [27][51]）。

### D12 跨 Work 共享：默认私有、显式 grant、epoch 撤销

**决策：** 事实默认 `work_uid` 私有；跨 Work 读取必须存在 `FactGrant{from_work, to_work, scope, purpose, issued_by, issued_at, expires_at, epoch}`。`FactRef` 携带 `grant_id`；`FactGrant` 撤销时递增 `to_work` 的 `fact_epoch`，所有旧引用立即失效（读取时校验 epoch）。跨 Work 事实的 `WorkspaceVersion` 仍指向来源 Work 的版本；目标 Work 的工作区不同则不能直接 `Current`，必须重新验证目标工作区中的对应锚点（例如同一仓库的不同 worktree），否则 `Unknown{GrantScopeMismatch}`。共享只读，不允许目标 Work 修改来源事实；目标 Work 要修改只能新建自己的事实版本并标注 `derived_from`。所有 grant/revoke 追加事件并审计。

**理由：** ① 用户要求 Work 隔离，但复用是价值；② 跨 Work 的事实若直接按来源版本 `Current`，会在不同工作区产生错误；③ epoch 撤销比逐条删除可靠；④ 与 03/07 的 Work 作用域、06 的 plan 隔离一致。

**依据：** [1] Work 隔离；[6] Context 作用域/fail-closed；[27][28] 交接/证据重取；本地 `WorkIsolation`（`subagent/work.rs:429`）目前只覆盖执行隔离，不含语义事实共享。

**反面证据与应对：** grant 管理摩擦、用户不想每次授权、过期导致旧决策失败。应对：默认提供「建议共享」而非自动共享；可按 workspace/project 发长期 grant；过期前提示；撤销立即生效并让目标决策 `NeedsReview`；审计日志可查。跨 Work 共享不复制原始证据，只引用 `EvidenceId`（15 负责可达性）。

**被否决的备选：** ① 全局事实池（隔离/隐私/污染扩散）；② 每个 agent 一份记忆（多副本、不一致）；③ 复制事实文本而不带版本/来源（无法失效）；④ 只靠 Work 目录隔离、不做语义 grant（无法防止上下文泄漏）。

### D13 外部资料锚点：条件请求、304/410、TTL 与内容摘要

**决策：** 外部事实的 `ExternalAnchor` 记录 `source`（URL/文档 id）、`revision`（ETag/Last-Modified/API version）、`content_digest`、`observed_at_ms`、`ttl_ms`、`last_checked_at_ms`、`status`。重检优先条件请求：`If-None-Match`/`If-Modified-Since`；304 → 继续 `Current` 到 TTL 结束；200 且摘要变化 → 失效相关事实并更新锚点；404/410 → `Unknown{ExternalGone}`（不是「事实为假」，除非语义明确）；网络错误/超时 → 保留 `Unknown{CheckFailed}`，不更新 TTL。TTL 按源类别：官方 API 文档 24h、博客/新闻 1h、用户提供的本地文档按文件摘要、无 ETag 的页面 6h；可配置上限（默认 7d）。外部事实默认 `Observed` 而非 `Verified`，除非有签名/权威版本。

**理由：** ① 用户明确问「外部资料何时过期」（U7）；② HTTP 条件请求是最便宜的重检；③ 410/404 与「内容变了」语义不同，不能混为一谈；④ 外部内容不可控，不能默认永久有效。

**依据：** [16] K8s 410 后重列；[17] XTDB 时间/有效期；[53] RFC 9111 条件请求与新鲜度（注意：RFC 9111 未定义 `stale-while-revalidate`，该扩展指令来自 RFC 5861，本文不使用）。

**反面证据与应对：** 服务器不支持 ETag/Last-Modified、限流、内容动态变化、时钟偏差。应对：无验证器时退化为内容摘要 + TTL；指数退避与每源并发上限；304 不刷新 `last_modified` 语义只延长 `checked_at`；`Unknown{CheckFailed}` 不冒充 `Current`；TTL 上限防止无限期；时钟用本地单调时间 + 墙上时间双记录，比较时容忍偏差。

**被否决的备选：** ① 外部事实永久有效（会假 Current）；② 每次全量抓取（成本/限流）；③ 只用 TTL 不用条件请求（浪费带宽）；④ 404 就当事实为假（过度推断）；⑤ 用模型记忆代替外部读取（不可靠）。

### D14 模型/提示/工具版本是依赖；模型重答不是验证

**决策：** `ModelState` 进入 `WorkspaceVersion`，包含 provider、model id、解码参数（temperature/top_p/seed 等）、`prompt_digest`（系统提示 + 工具 schema + Work 策略）、`tool_versions`。事实的 `dependencies` 可含 `Model`/`Tool`。规则：① `Observed` 事实（有工具输出/文件证据）在模型升级后仍可 `Current`，只要锚点匹配；② `Inferred`/`Assumed` 事实在模型/提示/工具版本变化后置 `Unknown{ModelChanged}`，需要时重算；③ **不能**用「再问模型一次是否仍然成立」作为验证；④ Work 可以 pin `ModelState` 以保证可复现，升级需显式迁移；⑤ 模型升级后的批量失效有预算与合并，避免一次升级让整个 Work 变 Unknown。

**理由：** ① 同一提示在不同模型/版本下可能给出不同结论（模型漂移、非确定）；② 工具版本变化会改变输出格式/行为；③ 用户要求同一 DeepSeek 快照做消融（U8），说明版本必须可控；④ 模型自评/自纠不可靠，不能作为验证。

**依据：** [36] CoT 不忠实；[37] 可复现构建的边界；[38] ChatGPT 行为随时间变化；[39] 温度 0 仍非确定；[48] 代码幻觉；[52] 置信度校准。

**反面证据与应对：** 模型升级导致大量 Unknown、频繁重算；pin 模型限制升级。应对：只对 `Inferred/Assumed` 降级，不碰 `Observed`；按需重算（被决策引用时）而非全量；提供「接受新模型结果」的批量操作；pin 是 Work 级可选，不强制全局；评测中单列模型升级场景。

**被否决的备选：** ① 忽略模型版本（同一事实在不同模型下被误认为同一）；② 模型升级全量失效（成本过高）；③ 重问模型确认（不可靠）；④ 把模型版本混入工作区 digest（语义混淆）。

### D15 存储、序列化、压缩、保留与迁移

**决策：** `kiana.fact_graph` schema v1；所有 JSON 经 `kiana-json`，digest 使用域分隔 `sha256("kiana.fact.<type>.v1\0" || canonical_json)`；集合使用 `BTreeMap/BTreeSet` 保证键序；禁止 `HashMap` 迭代进入序列化。事件追加；当 `events.len() > 4096` 或文档 > 8 MiB 时压缩：写入 `GraphCompacted{through, snapshot_digest}`，保留 ① 所有被决策引用的 `FactVersion`，② 所有用户确认/冲突未解/Unknown 的事实，③ 最近 256 条事件，④ 计数器与 grant；其余旧版本折叠为快照摘要（仍可按 id 从备份/归档取）。GC 只删除超过保留期（默认 180 天）、未被决策/回执/审计引用、且已压缩的事实版本；删除也写事件（可审计），不是物理静默删除。迁移：`version` 字段 + 逐版本迁移函数；写前做一次 `pre-migration` 备份（沿用现有配置迁移的备份模式）；旧文档缺失时创建空图；不兼容时拒绝加载并给出诊断，不静默重置。

**理由：** ① 字节稳定是 Kiana 的硬约束（JSON 走 `kiana-json`，已落盘数据依赖格式）；② 追加日志必须压缩，否则长 Work 会拖慢加载；③ 决策引用必须保版本，不能压缩掉；④ 迁移必须可回滚，符合 ADR-015 的持久化要求。

**依据：** [2] `work_context.rs` 的 `dispatch_digest`/`wire_digest` 已用 `kiana-json` + sha256；[3] durable store 的文档/事务；[4] Work 记录版本化；[14] 内容摘要/索引重建。

**反面证据与应对：** 压缩可能丢审计、GC 可能删掉未来引用、迁移可能损坏。应对：压缩只折叠事件与无引用旧版本，保留索引与摘要；GC 前扫描引用；备份 + 迁移 dry-run；`snapshot_digest` 用于校验；测试覆盖「压缩后回放一致」「迁移后旧决策仍可解析」；不引入 `serde_json` 直写。

**被否决的备选：** ① 事件无限增长（加载慢/磁盘）；② 只存当前快照（无法回放/审计）；③ `serde_json` 直写（字节不稳定，违反硬约束）；④ 每次迁移自动清空（数据丢失）；⑤ 一事实一文件（文件数/事务问题）。

### D16 落地位置：`kiana-session` 内模块，先兼容适配 14，后切换；不新增 crate

**决策：** P0 在 `crates/kiana-session/src/subagent/fact_graph/` 落地：`model.rs`（类型）、`store.rs`（`FactGraph` + `kiana.fact_graph` 文档）、`index.rs`（反向索引）、`invalidate.rs`（D6）、`admission.rs`（D7）、`decision.rs`（D8）、`recheck.rs`（D9）、`conflict.rs`（D10）、`anchor.rs`（D13/D14）、`revision_compat.rs`（14 未落地时的兼容适配器）。在 `crates/kiana-session/src/subagent/fact_guard.rs` 提供 Work 生命周期/工具包装层调用的门面。**不新增 crate**：`kiana-session` 已拥有 Work、durable store、subagent、context；新增 crate 会增加 32 crate 的编译/依赖负担，且事实图需要 `!Send` 的会话状态与 `LocalSet`。P0 的 `revision_compat.rs` 只实现 `RevisionView` 接口：读取现有 `git_workspace_revision`（`work_lifecycle.rs:626-652`）并补 `git status --porcelain=v2`、文件内容摘要、`EffectiveEnv` 指纹、搜索范围/配置摘要；它不进入事实模型，14 落地后删除并切换到 14 的 `RevisionStamp`。P1 再接入 14 的事件、15 的 `SourceAnchor`、08 的 `FactOracle`、03 的 `ReturnView.stale_facts`、07 的 `ContextManifest`。P2 视收益决定是否抽出 `kiana-factgraph` crate（触发条件：worker/memory 也需要写事实图，或 `kiana-session` 编译时间/依赖边界成为问题；不是默认计划）。

**理由：** ① 最小改动、复用现有 store/lease/Work 生命周期；② 避免新 crate 与循环依赖；③ 14 尚未落地，必须有兼容层才能先验证机制；④ 兼容层接口与 14 对齐，后续替换不改事实层；⑤ 32 crate 的现状要求谨慎增 crate。

**依据：** [1][2][3][4][6] 本地架构与上下文不变量；[14] 内容寻址/索引重建经验。

**反面证据与应对：** `kiana-session` 变大、兼容层与 14 双实现漂移、后续抽取成本。应对：模块内聚 + 明确 `pub(crate)` 边界；兼容层只实现 `RevisionView` 且用 14 的字段命名/类型镜像，配对照测试（同一工作区下 compat 与 14 的 `WorkspaceVersionId` 必须一致，或显式标记差异）；每季度评估抽取；如果 14 先落地，直接删 compat，不并行运行。P0 默认 `work.fact_graph.enabled=false` 仅用于开发测试，P1 在 Work 模式默认开、普通聊天关闭；开关与诊断走 config，不用 B 类环境变量。

**被否决的备选：** ① 现在就新建 `kiana-factgraph` crate（依赖/编译成本，且无第二个消费者）；② 放进 `kiana-memory`（那是检索候选，不是事实账本，会造成职责混淆）；③ 放进 `kiana-work`（当前不存在，且 Work 账本与事实图生命周期不同）；④ 放到 core（过重）。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// ---------- 标识与摘要 ----------
pub type FactId = String;       // "fact:<work_uid>:<seq>"，与 15 的 FactId=String 对齐
pub type DecisionId = String;   // "dec:<work_uid>:<seq>"
pub type ConflictId = String;
pub type GrantId = String;
pub type EventId = u64;
pub type Digest = String;       // "sha256:<hex>"，域分隔见 D15

pub struct WorkspaceVersion {
    pub stamp: RevisionStamp,        // 14：workspace + environment
    pub model: ModelState,
    pub scope: FactScope,
}
pub struct WorkspaceVersionId(pub String);

pub struct ModelState {
    pub provider: String,
    pub model: String,
    pub decode: DecodeParams,        // temperature/top_p/seed/...
    pub prompt_digest: Digest,       // system + tool schema + work policy
    pub tool_versions: BTreeMap<String, String>,
}
pub struct FactScope {
    pub work_uid: String,
    pub roots: Vec<RootId>,          // 14 的 root
    pub topics: Vec<String>,
    pub grant_ids: Vec<GrantId>,
}

// ---------- 来源与依赖 ----------
pub struct Observation {
    pub id: String,
    pub source: EvidenceId,          // 15
    pub selector: Selector,
    pub captured_at_ms: i64,
    pub content_digest: Digest,
    pub capture_status: CaptureStatus, // 15: Complete/Truncated/Partial/Opaque/Collected
    pub trust: TrustLevel,
    pub workspace: Option<WorkspaceVersionId>,
}
pub enum Selector {
    WholeFile,
    ByteRange { start: u64, end: u64 },
    Lines { start: u64, end: u64 },
    Symbol { kind: String, name: String },
    Glob { pattern: String },
    Query { text: String },
}
pub enum DepKey {
    File { root: RootId, path: RelPath, selector: Selector },
    Dir { root: RootId, path: RelPath, scope_digest: Digest },
    Command { argv_sha256: Digest, cwd: PathBuf, env_digest: Digest },
    Config { key: String, value_digest: Digest },
    Env { name: String, value_digest: Digest },
    Search { root: RootId, scope_digest: Digest, query_sha256: Digest },
    External { source: String, revision: Option<String>, etag: Option<String> },
    Model { provider: String, model: String, prompt_digest: Digest },
    Tool { name: String, version: String },
    Workspace { revision: WorkspaceVersionId },
    Fact { fact_id: FactId, version: u32 },
}
pub enum DepRelation { Read, Enumerated, Absent, Executed, DerivedFrom }
pub enum DepSource { ToolWrapper, ModelAsserted, Imported }
pub struct Dependency {
    pub key: DepKey,
    pub relation: DepRelation,
    pub observed_digest: Option<Digest>,
    pub asserted_by: DepSource,
}
pub enum DepsComplete {
    Complete,
    Partial { missing: Vec<String> },
    Unknown { reason: UnknownReason },
}

// ---------- 事实与状态 ----------
pub struct FactClaim {
    pub subject: String,             // 规范化 subject key
    pub predicate: String,
    pub value: FactValue,            // Bool/Number/Text/Json
    pub scope: ClaimScope,           // 路径/模块/Work/外部
    pub text: String,                // 渲染文本，供注入
    pub kind: FactKind,              // Observed/Derived/Assumed
}
pub enum FactState {
    Current { checked_at_ms: i64 },
    Historical { valid_to_ms: i64, superseded_by: Option<FactBinding> },
    Unknown { reason: UnknownReason, checked_at_ms: i64 },
}
pub enum UnknownReason {
    NoAnchor, AnchorIncomplete, CaptureOpaque, Conflict(ConflictId),
    ExternalExpired, ExternalGone, CheckFailed, GrantMissing,
    BudgetExhausted, ModelChanged, NotVerified, EventGap,
}
pub enum Confidence { Verified, Observed, Inferred, Assumed, Disputed }

pub struct FactVersion {
    pub fact_id: FactId,
    pub no: u32,
    pub claim: FactClaim,
    pub workspace: Option<WorkspaceVersion>,
    pub observation: String,
    pub evidence: Vec<EvidenceId>,       // 15
    pub dependencies: Vec<Dependency>,
    pub deps_complete: DepsComplete,
    pub provenance: Provenance,
    pub confidence: Confidence,
    pub score: Option<f32>,              // 仅排序，不作 Current 依据
    pub state: FactState,                // 加载时重算，持久化作缓存
    pub valid_from_ms: Option<i64>,
    pub valid_to_ms: Option<i64>,
    pub valid_to_estimated: bool,
    pub recorded_at_ms: i64,
    pub superseded_at_ms: Option<i64>,
    pub conflict_ids: Vec<ConflictId>,
    pub check: RecheckStamp,
}
pub struct FactBinding { pub fact_id: FactId, pub version: u32, pub claim_digest: Digest }
pub struct FactRecord {
    pub id: FactId,
    pub work_uid: String,
    pub subject_key: String,
    pub versions: Vec<FactVersion>,      // append-only
    pub head: u32,
}

// ---------- 冲突与决策 ----------
pub struct ConflictSet {
    pub id: ConflictId,
    pub work_uid: String,
    pub subject_key: String,
    pub facts: Vec<FactBinding>,
    pub reason: ConflictReason,
    pub resolution: Option<ConflictResolution>,
    pub detected_at_ms: i64,
}
pub struct ConflictResolution {
    pub winner: FactBinding,
    pub reason: String,
    pub by: Actor,
    pub at_ms: i64,
}
pub enum DecisionState {
    Proposed, Ready, Executing, Done, NeedsReview, Superseded, Abandoned,
}
pub struct PlanRef {
    pub plan_id: String,
    pub step_id: Option<String>,
    pub plan_digest: Digest,     // 计划文本摘要；只用于判断计划是否变，不作为事实
}
pub struct DecisionNode {
    pub id: DecisionId,
    pub work_uid: String,
    pub objective: String,
    pub choice: String,
    pub basis: Vec<FactBinding>,         // 固定版本，不用“最新”
    pub plan_ref: Option<PlanRef>,       // 06 的未执行计划/步骤；只引用，计划不是事实
    pub state: DecisionState,
    pub recheck: RecheckPolicy,
    pub executed_run: Option<String>,
    pub superseded_by: Option<DecisionId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
pub struct RecheckPolicy {
    pub max_age_ms: Option<i64>,
    pub on_workspace_change: bool,
    pub on_model_change: bool,
    pub cost_tier: CostTier,             // T0/T1/T2
    pub max_checks: u32,
}

// ---------- 变更与视图 ----------
pub struct ChangeSet {
    pub from: WorkspaceVersionId,
    pub to: WorkspaceVersionId,
    pub classes: BTreeSet<ChangeClass>,  // 14 的枚举
    pub paths: Vec<PathChange>,
    pub coverage: Coverage,              // 14
    pub observed_at_ms: i64,
}
pub struct PathChange {
    pub root: RootId,
    pub path: RelPath,
    pub kind: PathChangeKind,            // Added/Modified/Deleted/Renamed
    pub content_digest: Option<Digest>,
}
pub trait RevisionView {
    fn current(&self, scope: &FactScope) -> Result<WorkspaceVersion, RevisionError>;
    fn diff(&self, from: &WorkspaceVersionId, to: &WorkspaceVersionId) -> Result<ChangeSet, RevisionError>;
    fn file_digest(&self, root: &RootId, path: &RelPath, selector: &Selector) -> Result<Option<Digest>, RevisionError>;
    fn verify(&self, deps: &[Dependency]) -> Vec<DepCheck>;
}

// ---------- 事件、文档、存储 ----------
pub enum FactEvent {
    FactAsserted { version: FactVersion },
    FactSuperseded { id: FactId, by: FactBinding, at_ms: i64 },
    FactInvalidated { id: FactId, version: u32, reason: UnknownReason, changed: Vec<DepKey>, at_ms: i64 },
    FactChecked { id: FactId, version: u32, state: FactState, cost_ms: u64, at_ms: i64 },
    ConflictDetected { conflict: ConflictSet },
    ConflictResolved { id: ConflictId, resolution: ConflictResolution },
    DecisionProposed { decision: DecisionNode },
    DecisionTransitioned { id: DecisionId, from: DecisionState, to: DecisionState, reason: String, at_ms: i64 },
    GrantIssued { grant: FactGrant },
    GrantRevoked { id: GrantId, at_ms: i64 },
    GraphCompacted { through: EventId, snapshot_digest: Digest },
}
pub struct FactGraphDoc {
    pub version: u32,                    // 1
    pub next_fact_seq: u64,
    pub next_decision_seq: u64,
    pub next_conflict_seq: u64,
    pub next_grant_seq: u64,
    pub facts: BTreeMap<FactId, FactRecord>,
    pub decisions: BTreeMap<DecisionId, DecisionNode>,
    pub conflicts: BTreeMap<ConflictId, ConflictSet>,
    pub grants: BTreeMap<GrantId, FactGrant>,
    pub events: Vec<FactEvent>,
    pub compacted_through: Option<EventId>,
    pub snapshot_digest: Digest,
}
pub struct FactGraph { /* doc + reverse index + admission/recheck engines */ }
impl FactGraph {
    pub fn load(store: &DurableSessionStore, work_uid: &str) -> Result<Self, FactError>;
    pub fn append(&mut self, tx: &mut Tx, events: Vec<FactEvent>) -> Result<(), FactError>;
    pub fn invalidate(&mut self, change: &ChangeSet) -> InvalidationReport;
    pub fn admit(&self, now_ms: i64, budget: &mut Budget) -> AdmissionReport;
    pub fn preflight(&mut self, decision: &DecisionId, rev: &dyn RevisionView,
                     budget: &mut Budget, cancel: &CancellationToken) -> Result<Preflight, FactError>;
    pub fn snapshot_digest(&self) -> Digest;
}

// ---------- 预算与报告 ----------
pub struct Budget { pub max_checks: u32, pub max_tokens: u64, pub max_wall_ms: u64,
                    pub spent_checks: u32, pub spent_tokens: u64, pub spent_wall_ms: u64 }
pub struct InvalidationReport {
    pub candidates: usize, pub invalidated: usize, pub early_cutoff: usize,
    pub unknown: usize, pub decisions_needs_review: usize, pub elapsed_ms: u64,
}
pub struct AdmissionReport { pub admitted: usize, pub annotated: usize, pub suppressed: usize,
                             pub force_reread: usize, pub unknown_visible: usize }
pub struct Preflight { pub decision: DecisionId, pub result: PreflightResult,
                       pub changed: Vec<FactBinding>, pub cost_ms: u64 }
pub enum PreflightResult { Ready, NeedsReview, BlockedUnknown, UserOverride }
```

## 与其他模块的接口

### 接口表

| 模块 | 本模块消费 | 本模块提供 | 约束 |
|---|---|---|---|
| 14 workspace-environment | `RevisionStamp`、`WorkspaceRevision`、`WorkspaceChangeEvent`、`ChangeClass`、`Coverage`、`EnvironmentId`、`ContentTree.merkle_root` | 无（只读消费）；可选回报「事实依赖的路径/范围」用于预取，但不要求 14 实现 | 事实层不自己算工作区哈希；事件只作提示，边界必须 Verify；14 不做语义失效，`FactValidity` 归本模块。 |
| 15 receipt-evidence | `EvidenceId`、`SourceAnchor`、`EvidenceManifest`、`CaptureStatus`、`Claim`/`ClaimKind`、`Locator` | `FactBinding`/`FactRef` 供回执关联；`FactCandidate` 晋升结果；`Claim` 到 `FactClaim` 的映射函数 | 15 存原始证据；本模块只引用 id，不复制大文本；`CaptureStatus=Partial/Truncated/Opaque` → `deps_complete != Complete`；15 的 `ClaimKind::Unverified` 不能直接升 `Current`。 |
| 08 worker-runtime | `VersionAnchor`、`FactRef`、`FactState`（Fresh/Stale/Unknown）、`StartManifest.fact_states`、`WorkerReceipt.claims/unknowns/stale_facts` | `FactOracle::check(&[VersionAnchor]) -> Vec<FactState>`；`FactCandidate` 晋升；`SteerKind::FactStale` 的触发 | 08 的 `VersionAnchor::Git{commit,dirty,paths}` 不足以表达 config/env/untracked 内容；worker 请求相关事实时需升级为 `RevisionStamp`，否则返回 `Unknown{AnchorIncomplete}`，不能假装可比。 |
| 03 conversation-focus | `ReturnView.stale_facts`、`ReceiptRef.applies_to`、`EvidenceHandle` | `FactRefWire`（兼容字段）；`stale_facts` 的填充；`DecisionRef` 的版本 | 03 的 `FactRef` 是粗视图；决策必须用内部 `FactBinding`（带 version），UI 展示可用 wire；两者转换时保留 `id/claim/source/anchor/confidence/as_of_ms`。 |
| 07 worker-delegation | `ContextManifest.base`、`Fingerprint`、`DecisionRef`、`ObservationRef` | `FactSnapshot`（版本集合 + 准入结果）；`Decision` 的 basis 版本 | `Fingerprint` 的 head/tracked_dirty/untracked/config/env 是子集；缺 search scope/toolchain/per-root 时按 `Unknown` 处理，不把旧 `Fingerprint` 等同 14 的 `RevisionStamp`。 |
| 06 plan mode | `PlanRef`、计划步骤文本 | 决策的 `plan_ref`；计划步骤被引用的事实版本 | 计划不是事实；计划文本变化不自动改事实，反之亦然；只通过 `basis` 做失效。 |
| 05 PM/orchestrator | Work UID、objective、acceptance policy、run id | 事实/决策状态、`NeedsReview` 列表、preflight 结果 | 事实图不决定验收；验收结论由 acceptance-gate 产生，本模块只记录其证据/未知。 |
| 12 context compiler / `work_context.rs` | 当前 `WORK_CONTEXT_POLICY_VERSION`、`ContextRevision`、`work_context_attachment_with_header` | `<work-facts>` 有界块、`ContextRevision` 新增 `fact_version_set_digest`/`injected_fact_ids`/`stale_fact_ids` | 注入必须 fail-closed；`ContextRevision` 变更需升 policy version（v3）并保持旧字段可反序列化；事实块按信任级别转义。 |
| 10 acceptance-gate | 验收 verdict、证据 | `Decision` 执行记录、事实版本 | 本模块不替代验收；验收失败可作为新 `Observation` 触发事实复核。 |
| memory-rag | 无直接依赖（可共享检索 scope 摘要） | 事实的 `Search` 依赖键可提示检索范围 | 检索候选不是事实；不把 recall 分数当置信度。 |
| permissions | 权限决策（读/写/网络） | 事实来源的 trust/隔离标记 | 无 grant/越权的事实默认 `Suppress`；权限拒绝是 `Unknown/Blocked`，不是「事实为假」。 |

### 关键映射与兼容

| 旧/相邻类型 | 映射到本模块 | 说明 |
|---|---|---|
| 15 `WorkspaceFingerprint { fingerprint_id, vcs, diff_digest, config_digest, env_digest, toolchain_digest }` | `RevisionStamp`（新写路径）；旧回执只读兼容 | `WorkspaceFingerprint` 是 15 的旧视图，字段少于 14 的 per-root 内容树/search scope；新回执应写 `RevisionStamp`，旧数据迁移时保留 `fingerprint_id` 作为兼容别名。 |
| 08 `VersionAnchor::{Git,File,Scope,Command,External,Unknown}` | `WorkspaceVersion` 的粗粒度投影 / `ExternalAnchor` | `Git{commit,dirty,paths}` 只有 HEAD+dirty，无法区分「同一 commit 不同未提交内容」；这类 anchor 只能支持粗粒度 `Stale` 判断，不能支撑 `Current`。 |
| 03 `EvidenceHandle { source_id, observed_version, selector, status }` | `Observation` + `Dependency` | `status=Moved/Stale/Missing` 直接影响事实状态；`Missing` → `Unknown`，不是删除事实。 |
| 15 `Claim { claim_id, text, kind, evidence, applies_to, depends_on, falsification }` | `FactClaim` + `FactVersion` | `ClaimKind::Fact` 且证据/锚点通过才可 `Current`；`Assumption` → `Inferred/Assumed`；`Unverified` → `Unknown/NotVerified`；`AppliesTo::Planned` 没有实际锚点，不能 `Current`。 |
| 15 `CaptureStatus` | `DepsComplete` | `Complete` 才可能 `Complete`；`Truncated/Partial/Opaque/Collected` → `Partial/Unknown`。 |
| 03 `ReturnView.stale_facts: Vec<FactRef>` | `FactRefWire` + 内部 `FactBinding` | 展示用 wire；决策用内部绑定，避免「最新事实」竞态。 |
| 07 `Fingerprint` | `RevisionStamp` 的子集/兼容层 | 缺字段显式标 `Unknown`，不静默补默认值。 |
| 14 `WorkspaceChangeEvent` | `ChangeSet`（经 `RevisionView.diff` 验证） | 事件可能丢失/合并；不能仅凭事件把事实置 `Historical`。 |
| 05 `WorkRecord`/`WorkHeader` | `work_uid` 作用域 + `fact_graph_watermark` | 不改变 Work v2 schema；事实图独立文档。 |

**接口不变量：** ① 事实图不修改 15 的证据、不修改 10 的验收 verdict、不修改 14 的 revision；② 所有跨模块引用带版本/摘要，禁止裸 `id` 指向「最新」；③ 注入上下文的事实必须经过 `AdmissionEngine`；④ worker 只能读 `FactSnapshot`（已准入）和提交候选，不能直接读全图；⑤ 任何 `Unknown` 在协议里必须可表达，不能退化成「没有」；⑥ `ContextRevision` 的 fact 字段参与 digest，保证同一请求字节稳定。

## Kiana 现状差距与落地切入点

| # | 能力 | 现状（代码/文档） | 差距 | 切入点 |
|---|---|---|---|---|
| G1 | 事实/决策节点 | `crates/kiana-session/src/subagent/work_store.rs:765` `WorkRecord`、`:980` `WorkHeader` 只有 Work 状态/执行记录，没有 fact/decision；`WORK_RECORD_VERSION=1` | 无事实账本、无决策节点、无三态 | 新增 `kiana.fact_graph` 文档与 `fact_graph/` 模块（D1/D2/D16） |
| G2 | 上下文版本 | `crates/kiana-session/src/work_context.rs:717` `ContextRevision` 只有 revision_id/conversation_id/work_ids/role/policy_version/source_entry_ids/excluded_entries/focus_applied/status/work_uid/degraded_reason/token_estimate/final_request_digest/created_at_ms | 没有 fact ids/版本集合，无法判断「这次注入用了哪版事实」 | 新增 `fact_version_set_digest`、`injected_fact_ids`、`stale_fact_ids`；policy version v3；`build_context_revision` 计算摘要 |
| G3 | 事实注入 | `work_context.rs:822` `work_context_attachment_with_header` 只注入 `<work-context source="user_data">` 的 Work 作用域内容 | 没有 `<work-facts>`，没有准入/未知展示 | 增加有界 `<work-facts source="fact_graph">`，只放 `Admit/Annotate`，带 state/as_of/source/conflict；超预算裁剪并记录 |
| G4 | 证据锚点 | `crates/kiana-session/src/subagent/work.rs:379` `WorkEvidence` 有 `args_sha256/output_sha256`；`verify.rs:137 verify_work` 只验哈希 | 没有 selector/range/依赖/版本适用性；验收不会因事实过期而失败 | 扩展 `WorkEvidence`/`WorkerReceipt` 携带 `Observation`/`RevisionStamp`；`verify_work` 增加锚点检查（验收 verdict 仍归 10） |
| G5 | 工作区版本 | `crates/kiana-session/src/agent_session/work_lifecycle.rs:626-652` `git_workspace_revision` 只返回 `git:<sha>` / `git:<sha>+dirty` | 没有 untracked 内容、config/env、search scope、per-root 内容树；同一 commit 不同 dirty 内容不可区分 | `revision_compat.rs` 先补；14 落地后切 `RevisionStamp`；禁止事实层用 `+dirty` 直接当完整版本 |
| G6 | 环境指纹 | `crates/kiana-config/src/settings/env.rs:148` `EffectiveEnv` 有 variables/origins/diagnostics/trusted，可构造脱敏指纹 | 没有把 env 变化接入 Work 事实；没有 version 依赖 | 计算 `env_digest` 作为 `Dependency::Env`/`WorkspaceVersion` 输入；不存 secret 明文 |
| G7 | 沙箱文件访问审计 | `crates/kiana-sandbox/src/{bwrap,landlock,execution_policy,policy,spawn}.rs` 只有限制，没有 strace/fanotify 审计 | shell 依赖不可观测，容易假 Current | v1 保守 `Workspace` 依赖/`deps_complete=Unknown`；P2 可选审计；D5/D9 |
| G8 | durable store | `crates/kiana-session/src/durable_store.rs:427` `DurableSessionStore`，per-session JSONL + owner lease + `Tx`/`DocTarget::session` | 可承载，但没有 fact graph 文档定义 | 新增 `DocDefinition`，复用 `Tx`；测试崩溃恢复/owner 争用 |
| G9 | Work 生命周期 | `work_lifecycle.rs` 有 Work 状态、恢复、revision；`continuity.rs:30-40` 有 `work/` 账本目录 | 没有事实/决策的 start/finish/preflight 钩子 | 在 Work 开始/结束/恢复/交付插入 `FactGraph::load/invalidate/admit/preflight`；不新起调度器 |
| G10 | Worker 回执 | `subagent/work.rs:458` `WorkResult` 有 terminal/usage/acceptance/evidence/...；`work.rs:146` `WorkRequest` 有 plan_id/profile_hash/acceptance | 没有 `FactCandidate`/决策引用/未知列表 | 扩展 `WorkResult`/`WorkerReceipt`（08 的 `WorkerReceipt` 目标）与晋升逻辑 D11 |
| G11 | 记忆/检索 | `crates/kiana-memory/src/{entry.rs,recall.rs}` 有 `MemoryEntry`/`RecallCandidate`/`RecallReport` | 召回不是事实有效性；没有版本/失效 | 不把 memory 当事实源；事实图可引用其 `source`，但状态独立判断 |
| G12 | 冲突/三态/预算类型 | 全仓没有 `FactState`/`ConflictSet`/`RecheckBudget` | 从零定义 | `fact_graph/model.rs`；先写类型与属性测试 |
| G13 | JSON/摘要 | `work_context.rs:695 dispatch_digest`、`:706 wire_digest` 已用 `kiana_json::stringify` + sha256；`ARCHITECTURE.md` §4.3 硬约束 | 新文档需要同样的域分隔/digest/排序 | D15；`snapshot_digest` 与 golden 测试 |
| G14 | 评测 | `acceptance.rs`、`verify.rs` 有验收；没有事实失效评测 | 无法证明「少 token/少时间且不降正确率」 | 第 10 节 3 臂 + 确定性测试 |

### 落地阶段（建议顺序，每阶段可独立回滚）

**P0（2–3 周，机制可测）：** `fact_graph/model.rs`、`store.rs`、`index.rs`、`revision_compat.rs`、`invalidate.rs` 的纯函数；`kiana.fact_graph` 文档；`ContextRevision` v3 字段与 `<work-facts>` 注入（默认关闭）；工具包装层记录 `Observation`/`Dependency`（先覆盖 read/grep/shell/test/web_fetch）；10 个确定性测试通过。验收标准：同一事件日志回放 digest 一致；无关变更不失效；dirty/untracked 可失效；`Unknown` 可见。

**P1（3–4 周，接入 Work）：** `decision.rs`、`admission.rs`、`conflict.rs`、`recheck.rs`；Work 开始/结束/恢复/preflight 钩子；worker `FactCandidate` 晋升；`ReturnView.stale_facts`/`WorkerReceipt` 接入；14 的 `RevisionStamp`/`WorkspaceChangeEvent` 替换 compat；3 臂离线评测。验收标准：决策 preflight 在事实变化时进入 `NeedsReview`；陈旧注入率 ≤2%；无谓重检率可观测；token/墙钟相对基线下降 ≥15%/20% 且独立验收不下降 >2pp。

**P2（按需）：** 外部 ETag/410/TTL、跨 Work grant、sandbox 审计、14 事件实时接入、抽取 crate 评估。每项都有独立开关与指标，不通过就不默认开。

### 配置与默认值（走 settings，不走 B 类环境变量）

| 键 | 默认 | 说明 |
|---|---|---|
| `work.factGraph.enabled` | Work 模式 true / 普通聊天 false | 总开关；P0 默认 false 供开发 |
| `work.factGraph.maxFactsPerInjection` | 24 | 注入事实条数上限 |
| `work.factGraph.maxTokensPerInjection` | 1,500 | 事实块 token 上限 |
| `work.factGraph.recheck.maxChecksPerWork` | 200 | 每次 Work 重检次数 |
| `work.factGraph.recheck.maxChecksPerDecision` | 20 | 每个决策重检次数 |
| `work.factGraph.recheck.maxTokensPerWork` | 20,000 | 重检工具输出 token |
| `work.factGraph.recheck.maxWallMsPerWork` | 120,000 | 重检墙钟上限 |
| `work.factGraph.external.defaultTtlMs` | 21,600,000（6h） | 无验证器外部源 |
| `work.factGraph.external.maxTtlMs` | 604,800,000（7d） | TTL 上限 |
| `work.factGraph.modelChangePolicy` | `degrade-inferred` | `ignore`/`degrade-inferred`/`invalidate-all` |
| `work.factGraph.conflictPolicy` | `suggest` | `suggest`/`ask`/`block` |
| `work.factGraph.retentionDays` | 180 | 事实版本保留 |
| `work.factGraph.compactAfterEvents` | 4096 | 压缩阈值 |
| `work.factGraph.maxDocBytes` | 8,388,608 | 分片阈值 |

所有配置通过 `kiana-config` 的 typed settings 解析，带默认值、逐字段 fallback 与诊断；不新增 B 类环境变量；敏感值（token、密钥）只以脱敏摘要进入 `env_digest`，事实文本落盘前按 15 的脱敏规则处理。

## 验证与评测

### 确定性测试（CI 必跑）

命令：`cargo nextest run -p kiana-session fact_graph`；`cargo test -p kiana-session --doc fact_graph`（若有 doctest）；`cargo clippy -p kiana-session`；`cargo fmt --check -p kiana-session`。

| 编号 | 测试 | 构造 | 期望 |
|---|---|---|---|
| T1 | 无关变更不失效 | 事实依赖 `src/a.rs`，改 `src/b.rs` | `Current` 不变，`InvalidationReport.invalidated=0` |
| T2 | 注释/范围外变更不失效 | 事实 selector 为 `fn foo` 的符号范围，改函数外注释 | 该事实 `Current`；若 selector=whole file 则 `Unknown/Historical`（对照） |
| T3 | tracked dirty 内容变化 | 同一 commit，修改已跟踪文件但未提交 | 依赖该文件的 `Current` → `Unknown/Historical`；无关事实不变 |
| T4 | untracked 新文件 | 事实是「目录中没有 `x.rs`」的负依赖；新增 `x.rs` | 负依赖命中，事实失效；删除后恢复需重检 |
| T5 | 配置变化 | 事实依赖 `config.shell.timeout`；修改配置 | 该事实失效；依赖其他 key 的事实不变 |
| T6 | 环境变化 | 事实依赖 `PATH`/`HOME` 摘要；改 env | 失效；不泄漏具体 secret 值 |
| T7 | 搜索范围变化 | 事实依赖 `grep` 的 `scope_digest`；改 scope | 失效；`query_sha256` 相同但范围不同也失效 |
| T8 | 同 commit 不同 dirty | 两次捕获同一 HEAD，dirty 内容不同 | 两个 `WorkspaceVersionId` 不同；旧事实不能 `Current` |
| T9 | 模型升级 | `Observed` 与 `Inferred` 两条事实；改 `ModelState` | `Observed` 保持 `Current`；`Inferred` → `Unknown{ModelChanged}` |
| T10 | 范围重叠 | 事实 selector=`ByteRange(100..200)`；改 150 与改 300 | 前者失效，后者保持 |
| T11 | early cutoff | 改文件后立即改回原内容 | 摘要相同 → 不失效（或失效后一次重检恢复 `Current`） |
| T12 | 决策复核不自动改写 | 决策 basis 失效 | 状态 `NeedsReview`；`choice`/`basis` 文本不变；不自动 `Superseded` |
| T13 | Unknown 可见 | 缺失锚点/`CaptureOpaque` | 注入块出现「未知」；`AdmissionReport.unknown_visible>0`；不被静默丢弃 |
| T14 | 追加回放一致 | 同一事件序列重新加载两次 | `snapshot_digest` 相同；版本顺序/字节一致 |
| T15 | 崩溃恢复 | 在 `Tx` 提交前后模拟中断，重开 store | 要么完整提交、要么完整回滚；无半写事实 |
| T16 | 跨 Work 拒绝/过期 | 无 grant、grant 过期、epoch 撤销 | `Suppress`/`Unknown{GrantMissing}`；不泄漏 |
| T17 | 污染隔离 | 被 `Quarantine` 的来源事实 | 不 `Admit`；不进入决策；记录来源 |
| T18 | 预算耗尽 | 大量候选 + 小预算 | 未检事实 `Unknown{BudgetExhausted}`；依赖决策 `NeedsReview` |
| T19 | 外部 304/410/TTL | mock server：304、200 变化、410 | 304 保持；200 变化失效；410 `Unknown{ExternalGone}`；TTL 到期触发检查 |
| T20 | 冲突集合 | 两个来源给不同值 | 生成 `ConflictSet`；未解决前不 `Current`；解决后有 `ConflictResolution` |
| T21 | 属性测试/参考模型 | 固定种子 10,000 次随机 assert/invalidate/decision 操作 | 与朴素参考模型的状态集合、失效集合一致（允许保守 `Unknown` 超集，不允许假 `Current`） |
| T22 | JSON golden | 代表性图序列化 | 与 `insta` 快照字节一致；键序/数字格式稳定；无 `serde_json` 直写 |
| T23 | 迁移/压缩 | v0→v1、超事件阈值压缩 | 迁移后旧决策可解析；压缩后可回放；备份存在 |
| T24 | 注入有界 | 100 条事实、低 token 预算 | 只注入预算内事实；裁剪有记录；`ContextRevision` digest 稳定 |
| T25 | Worker 候选 | 候选无证据/锚点不匹配/冲突 | 不晋升为 `Current`；返回原因；不写共享图 |

**属性测试的参考模型：** 用一个无索引的朴素实现（遍历所有事实、逐依赖比较）作为 oracle；对随机生成的事实/变更/决策，断言：① 索引结果与朴素结果的 `Current` 集合一致；② 索引允许更保守（把可 `Current` 的标 `Unknown`），但不允许把实际失效的标 `Current`；③ 决策 `NeedsReview` 是实际 basis 失效的超集（不能漏）。这样即使优化算法有 bug，也只会多查不会错信。

### 3 臂离线评测（用户要求，U8）

**固定条件：** 同一模型与 snapshot（例如 `deepseek-v4.1-flash` 的固定版本/参数，temperature=0，固定 seed 若支持）；同一工具版本；同一仓库快照与任务集；同一 acceptance 判定器（独立于 Work 模型，判据固定；人工抽检 20%）。所有臂共享同一初始事实/观察，避免信息差。

| 臂 | 设置 | 目的 |
|---|---|---|
| A `fact-graph` | 完整模块：事实图 + 局部失效 + 决策 preflight + 准入 | 测收益 |
| B `recompute` | 不用事实图，每轮重新读取/重算（长上下文或全量工具） | 成本基线 |
| C `stale-memory` | 记录并直接注入上次事实，不做失效/准入（朴素记忆） | 错误基线，测陈旧风险 |

**任务集：** 36 个真实/半真实编码 Work（来自 Kiana 自身开发任务 + 合成变更），每个 Work 包含 3 个变更阶段：无关文件变化、相关工作区 dirty/untracked、配置/环境/外部资料变化；共 108 个 episode。任务覆盖：读代码后回答、改代码、跑测试、查外部 API、跨文件重构。每个 episode 记录变更 ground truth（哪些事实应失效）。

**主指标（必须报告）：**

- **独立验收率**：由 acceptance-gate 按固定判据给出的通过率（不接受 Work 自报）；A 相对 B 的非劣性边界 3pp，目标 ≥ B。
- **假完成率**：Work 声称完成但验收失败/测试失败/关键事实为 `Unknown` 的比例；A 不得比 B 高 >2pp。
- **总 token**：模型输入+输出+重检工具输出的总和；目标 A 比 B 低 ≥15%。
- **墙钟时间**：从任务开始到验收决定；目标 A 比 B 低 ≥20%。

**过程指标（诊断用）：**

- 陈旧注入率：注入时已失效的事实 / 注入事实总数；目标 ≤2%。
- 无谓重检率：重检结果为 `Current` 的次数 / 重检总数；用于调预算，不追求越低越好。
- 决策重绑率：basis 变化后正确进入 `NeedsReview` 并更新/确认的决策 / 应复核决策；目标 ≥95%。
- 失效精确率/召回率：相对 ground truth 的失效事实集合；召回优先（宁可多失效不可假 Current）。
- `Unknown` 可见率：`Unknown` 事实在上下文/决策中被表达的比例。
- 上下文事实 token 占比、P95 preflight 延迟、崩溃恢复成功率。
- 每 Work 重检次数/成本；预算耗尽次数。

**统计与门禁：** 配对 bootstrap 95% CI；主指标按任务聚类；A 与 B 的验收率做非劣性检验（边界 3pp），成本做 superiority；C 只用于展示风险，不作为采用依据。**Kill criteria：** 若两轮迭代后 A 的验收率低于 B 超过 3pp，或 token/墙钟没有 ≥10% 改善，或假完成率上升 >2pp，则默认关闭 `work.factGraph.enabled`，保留代码与测试；若陈旧注入率 >5% 或出现一次「事实已失效但被当 Current 执行写操作」，立即回滚默认开关并复盘。评测脚本不进入生产构建，结果归档（模型版本、快照、任务集、随机种子、原始日志）。

## 未解决风险

| 编号 | 风险 | 可能性/影响 | 应对 | 残余风险 |
|---|---|---|---|---|
| R1 | **未观测依赖导致假 Current**：shell/动态加载/网络读取的文件未被工具包装层记录，事实被误判为当前，进而执行错误写入。 | 高/高 | 不可观测 shell 追加 `Workspace` 保守依赖或 `deps_complete=Unknown`；高风险操作强制 preflight；P2 可选 strace/fanotify；评测专门注入 shell 读写场景。 | 仍有无法审计的子进程/远程副作用；只能降低，不能归零。 |
| R2 | 模型自报依赖不完整/伪造。 | 高/中 | 自报只标 `ModelAsserted`，不能 `Complete`；自动捕获优先；晋升时校验。 | 工具未覆盖的输入仍可能漏。 |
| R3 | 依赖图/事实数量爆炸，加载与失效变慢。 | 中/中 | 反向索引分桶、闭包上限、压缩、按 Work 分片、只对决策引用的事实建节点。 | 超大 Work 仍需分片/抽样。 |
| R4 | 版本抖动/Unknown 泛滥，用户觉得系统「什么都不知道」。 | 中/高 | 早停、内容摘要复用、TTL 分级、`Annotate` 优先、诊断展示原因、预算可调。 | 不确定性与成本之间的取舍无法完全消除。 |
| R5 | 14 未落地或与 compat 双实现漂移。 | 中/高 | 兼容层只实现 `RevisionView`；对照测试同一工作区 digest；14 落地即删；接口版本化。 | 过渡期可能有两套版本语义。 |
| R6 | 事件丢失/乱序/时钟偏差导致漏失效。 | 中/高 | 边界 Verify 兜底；事件只作提示；单调时间 + 墙钟双记录；relist 式全量校验。 | 极端时钟跳变仍可能误判。 |
| R7 | 冲突优先级/来源可靠性判断错误。 | 中/中 | 默认建议不自动裁决；高风险问用户；规则可配置/可测试；展示双方证据。 | 规则无法覆盖所有领域。 |
| R8 | 污染/越权事实进入上下文。 | 中/高 | 权限/隔离优先、`Quarantine`、grant、来源信任、冲突检测；不把模型置信度当权限。 | 供应链/工具本身被攻破仍可能。 |
| R9 | Worker 晋升瓶颈/延迟。 | 中/中 | 批量、复用锚点、只晋升会被引用的事实、快速通道（低风险 Observed）。 | 高并发下仍有排队。 |
| R10 | 压缩/GC 丢失审计或未来引用。 | 低/高 | 保留被引用版本、压缩前扫描、备份、dry-run、`snapshot_digest`。 | 运维误操作仍可能。 |
| R11 | 迁移/字节格式破坏已落盘数据。 | 低/高 | schema 版本、迁移测试、备份、拒绝静默重置；`kiana-json` golden。 | 旧版本兼容需要持续维护。 |
| R12 | 评测任务太简单/判定器偏差，收益不可外推。 | 中/高 | 真实任务 + 合成变更、独立判定、人工抽检、报告 CI、预注册指标与 kill criteria。 | 评测与真实使用仍有分布差。 |
| R13 | 大文件哈希/命令重检阻塞单线程事件循环。 | 中/中 | 有界 blocking 线程池 + channel，只传 Send 数据；分块/上限；取消。 | 极端大仓库仍有延迟。 |
| R14 | 事实文本泄漏密钥/隐私。 | 中/高 | 落盘前脱敏、`env_digest` 只存摘要、来源信任/权限、审计；不存 secret 明文。 | 工具输出可能包含未识别秘密。 |
| R15 | 跨 Work 共享导致隔离破坏。 | 低/高 | 默认私有、显式 grant、epoch 撤销、只读、审计。 | 用户误授权仍可能。 |
| R16 | 模型升级导致大量推断事实 Unknown，体验下降。 | 中/中 | `degrade-inferred`、按需重算、批量接受、pin 模型可选；不碰 Observed。 | 升级窗口内可靠性下降。 |
| R17 | 事实级增量失效缺少直接研究证据，收益可能低于预期。 | 中/高 | 3 臂评测 + kill criteria；先 P0 机制测试再默认开；不把构建系统结论当本场景结论。 | 即使机制正确，任务分布可能不需要。 |
| R18 | `ContextRevision`/协议变更破坏旧客户端。 | 中/中 | 加字段带默认、policy version v3、旧字段保留、fast-forward 测试。 | 旧快照/客户端仍需迁移。 |

**最大风险：R1（未观测依赖导致假 Current）。** 它不是普通的性能问题，而是「系统自信地使用错误事实并执行写操作」的正确性问题。缓解顺序必须是：先保守（`Unknown`/`Workspace` 依赖），再逐步增加可观测性（工具包装、sandbox 审计、MCP 声明），最后才谈优化；任何优化都不能以降低「失效召回」为代价。评测中把「陈旧事实被当 Current 执行」设为一级事故指标，出现即回滚默认开关。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 状态说明：`已核实` 表示本次核查确认来源存在且引用与原文一致；`修正` 表示来源存在但原表述/数字有偏差，本文采用修正后的说法；`未核实` 只出现在附录，且不支撑任何决策。

[1] Kiana 仓库，`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`（Work v2、W1–W6、`select_tip_run`）。locator: `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`。核查状态：已核实。

[2] Kiana 仓库，`crates/kiana-session/src/work_context.rs`（`ACTIVE_WORK_CUSTOM_TYPE:26`、`WORK_CONTEXT_POLICY_VERSION:38`、`ScopedProjection:232`、`scope_projection:370`、`dispatch_digest:695`、`wire_digest:706`、`ContextRevision:717`、`build_context_revision:762`、`work_context_attachment_with_header:822`）。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs:26-822`。核查状态：已核实。

[3] Kiana 仓库，`crates/kiana-session/src/durable_store.rs`（`DurableSessionStore:427`、`Tx`、`DocTarget::session`、owner lease）。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/durable_store.rs:427`。核查状态：已核实。

[4] Kiana 仓库，`crates/kiana-session/src/subagent/work_store.rs`（`WORK_RECORD_VERSION=1`、`kiana.work_records` `DocDefinition:40`、`WorkRecord:765`、`WorkHeader:980`、`WorkRecoveryReport:1128`）。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/work_store.rs:40-1128`。核查状态：已核实。

[5] Kiana 仓库，`crates/kiana-session/src/subagent/verify.rs`（`EvidenceVerdict:24`、`verify_work:137`；只验哈希，不做版本适用性检查）。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/verify.rs:24-137`。核查状态：已核实。

[6] Kiana 仓库，`docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md`（I1–I12：唯一编译路径、scoped projection、fail-closed、Work-scoped checkpoint、trust levels、ContextRevision）。locator: `/home/ctyun/code/kiana/docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md`。核查状态：已核实。

[7] Kiana 仓库，`crates/kiana-config/src/settings/env.rs`（`EffectiveEnv:148`、variables/origins/diagnostics/trusted；脱敏 env 指纹来源）。locator: `/home/ctyun/code/kiana/crates/kiana-config/src/settings/env.rs:148`。核查状态：已核实。

[8] Kiana 仓库，`crates/kiana-session/src/agent_session/work_lifecycle.rs`（`git_workspace_revision:626-652`，只返回 `git:<sha>`/`git:<sha>+dirty`）；以及 `crates/kiana-session/src/continuity.rs:30-40` 的 `work/` 目录。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_lifecycle.rs:626-652`。核查状态：已核实。

[9] Bazel, "Skyframe" reference. locator: https://bazel.build/reference/skyframe（SkyFunction 通过 `env.getValue` 动态登记依赖；直接读文件系统形成 unregistered dependency；失效沿反向传递闭包；change pruning；节点值 all-or-nothing）。核查状态：修正（原文没有「整棵子树重建」的表述；「resurrected」描述下游恢复，不是 green）。

[10] Salsa, "Algorithm". locator: https://salsa-rs.github.io/salsa/reference/algorithm.html（revision、durability、backdating；durability 四级 LOW/MEDIUM/HIGH/NEVER_CHANGE）。核查状态：修正（页面未使用 `changed_at`/`verified_at` 术语；backdating 按机制描述；不要把它写成显式字段）。

[11] Rust Compiler Development Guide, "Incremental compilation in detail". locator: https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation-in-detail.html（DepNode 指纹、red-green、128-bit 哈希宽度）。核查状态：修正（页面未使用 "backdate" 一词；128 位是哈希/指纹宽度，不是 DepNode key 的专有属性）。

[12] Turborepo, "Caching". locator: https://turborepo.dev/docs/crafting-your-repository/caching（global hash + task hash 两级；包级输入表；任一输入变化即 miss）。核查状态：修正（原文是两个哈希，不是「global + 每包 package hash」三级；包级输入是表格，不是第三级缓存键）。

[13] dbt, "Node selector methods" / state selection. locator: https://docs.getdbt.com/reference/node-selection/methods（`state:modified` 的 body/configs/relation/persisted_descriptions/macros/contract 子选择器；`--state`/`DBT_ENGINE_STATE` 指定 manifest）。核查状态：修正（基线 manifest 不必然是「上次成功运行」；tags/meta 的排除规则按原文限定）。

[14] Cursor, "Securely indexing large codebases". locator: https://cursor.com/blog/secure-codebase-indexing（Merkle 树逐文件哈希；embedding 按 chunk 内容缓存复用；time-to-first-query；3.2MB 示例中的 SHA-256）。核查状态：修正（指标名是 time-to-first-query，不是 TTFF；原文只说按 chunk 内容缓存，未明说「内容哈希」；SHA-256 出现在示例，不是全篇所有路径的唯一算法声明）。

[15] Sourcegraph, O. P. Geirsson, "SCIP - a better code indexing format than LSIF". locator: https://sourcegraph.com/blog/announcing-scip（2022-06-08；SCIP 是代码索引格式，原文描述的是计划中的增量索引：后端只需索引变更文件，而不是每个 commit 全量重建；原文并未称其“内容寻址”或“按 commit 生成”）。核查状态：修正（原标题/作者/日期与描述按 2026-11-27 直接抓取页面更正；原引用“Announcing SCIP/内容寻址/按 commit 生成”不成立，已从 D2/D4/D5 的依据中移除）。

[16] Kubernetes, "API Concepts". locator: https://kubernetes.io/docs/reference/using-api/api-concepts/（resourceVersion、watch、410 Gone、relist；etcd 默认保留约 5 分钟变更，可配置）。核查状态：修正（原文未把 resourceVersion 字面称为 "opaque"；410 后允许 get 或 list；5 分钟是 etcd3 默认且可配置）。

[17] XTDB, "Time in XTDB". locator: https://docs.xtdb.com/about/time-in-xtdb.html（双时间；默认 system-time 最佳已知 + valid-time as-of-now；`FOR ALL VALID_TIME`/`FOR ALL SYSTEM_TIME`；纠错关闭旧 system-time 区间并新增版本）。核查状态：修正（默认视图与语法按原文；不要写成「valid-time 默认历史」）。

[18] Zep/Graphiti, "Zep: A Temporal Knowledge Graph Architecture for Agent Memory". locator: https://arxiv.org/abs/2501.13956（`EntityEdge` 的 valid_at/invalid_at 与 created_at/expired_at；矛盾软失效保留历史；本地代码 `/home/ctyun/code/kiana/reference_project/graphiti/graphiti_core/edges.py:227-257`、`.../utils/maintenance/edge_operations.py:762-880`）。核查状态：已核实（本地引用已抽查）。

[19] Mem0, V3 additive extraction. locator: `/home/ctyun/code/kiana/reference_project/mem0/mem0/memory/main.py:918-963`、`.../configs/prompts.py:468-513`、`.../memory/storage.py:148-185`（ADD-only、UUID 映射、history/linked_memory_ids）。核查状态：已核实（本地引用已抽查）。

[20] Letta, "Memory blocks (core memory)". locator: https://docs.letta.com/guides/agents/memory-blocks（label/description/value/limit；多 agent 共享；整体替换式 LWW；read_only）。核查状态：修正（「无版本历史」是推断，文档未直接这样声称；LWW 描述按文档）。

[21] LangGraph, "Persistence" (LangGraph docs). locator: https://docs.langchain.com/oss/python/langgraph/persistence（checkpointer 按 thread 保存图状态快照；支持 time travel、human-in-the-loop、fault tolerance；与跨 thread 的 store 区分）。核查状态：已核实（2026-11-27 直接抓取；原引 arXiv:2410.09071 经核查是无关的医学图像水印论文，已替换为官方文档）。

[22] SWE-Bench+, "SWE-Bench+: Enhanced Coding Benchmark for LLMs". locator: https://arxiv.org/abs/2410.06992（2,294 issues/12 仓库；32.67% solution leakage）。核查状态：已核实。

[23] TRACE, "TRACE: Governing Memory Validity in Evolving Multi-Agent Systems". locator: https://arxiv.org/abs/2609.33517（D_a + state epoch + source receipts；memory admission；有界 Return View；显式失效规则）。核查状态：已核实。

[24] Concord, "When Agent Context Goes Stale: Incoherence in Volatile Agent Context". locator: https://arxiv.org/abs/2610.05281（source-bound block、anchor/observed version/selector/range、双向索引、update/annotate/suppress、事务）。核查状态：已核实。

[25] LongMemEval, "LongMemEval: Benchmarking Chat Assistants on Long-Term Interactive Memory". locator: https://arxiv.org/abs/2410.10813（ICLR 2025；知识更新退化）。核查状态：修正（30.3–55.1% 是相对 oracle 的下降；绝对差 26.4/41.0/25.6/32.2 个百分点；knowledge-update 的 0.833/0.667/0.208/0.375 来自 Appendix B Table 7 人工评测，97 题、5 标注者，不是主自动评测）。

[26] "When Retrieval Hurts Code Completion: A Diagnostic Study of Stale Repository Context". locator: https://arxiv.org/abs/2605.14478（17 个 helper 签名变更、5 个 Python 仓库、stale-only 条件）。核查状态：已核实。

[27] "Semantic Context Handoff with On-Demand Evidence for Long-Horizon Agents". locator: https://arxiv.org/abs/2611.24357（150-task SWE-bench；evidence recovery 使 Pass@1 80.0%→86.9%，token/时间基本不变）。核查状态：已核实。

[28] "Beyond Token Savings: A Systematic Study of Context Compression in LLM Agents". locator: https://arxiv.org/abs/2609.32961（约 35,000 次 agent run；压缩策略并非总省时）。核查状态：已核实。

[29] "The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management". locator: https://arxiv.org/abs/2508.21433（观察掩码 vs LLM 摘要；成本减半，解率相当或略高）。核查状态：已核实。

[30] "Towards a Science of Scaling Agent Systems". locator: https://arxiv.org/abs/2512.08296（260 配置、6 benchmark、5 架构；跨验证 R²=0.373）。核查状态：已核实。

[31] "ArborMem: Navigating Interaction States with Memory Forests". locator: https://arxiv.org/abs/2608.17534；本地 `/home/ctyun/code/kiana/reference_paper/ArborMem: Navigating Interaction States with Memory Forests/main.tex`（LongMemEval +9.00、LoCoMo +10.31）。核查状态：已核实。

[32] ACE, "Agentic Context Engineering: Evolving Contexts for Self-Improving Language Models". locator: https://arxiv.org/abs/2510.04618（brevity bias/context collapse；generate-reflect-curate；structured incremental updates）。核查状态：已核实。

[33] MAST, "Why Do Multi-Agent LLM Systems Fail?". locator: https://arxiv.org/abs/2503.13657（1600+ traces、7 frameworks、14 failure modes/3 categories、κ=0.88）。核查状态：已核实。

[34] Anthropic, "How we built our multi-agent research system". locator: https://www.anthropic.com/engineering/multi-agent-research-system（多 agent 在 research eval 上 +90.2%，但约 4× chat tokens）。核查状态：已核实。

[35] Agentless, "Agentless: Demystifying LLM-based Software Engineering Agents". locator: https://arxiv.org/abs/2407.01489（SWE-bench Lite 32.00%、$0.70、固定三阶段）。核查状态：已核实。

[36] "Language Models Don't Always Say What They Think: Unfaithful Explanations in Chain-of-Thought Prompting". locator: https://arxiv.org/abs/2305.04388（CoT 解释可能不忠实；准确率最多下降 36%）。核查状态：已核实。

[37] "Reproducible Builds: Increasing the Integrity of Software Supply Chains". locator: https://arxiv.org/abs/2104.06020（Debian 95%+ 可复现；时间戳等不可复现因素）。核查状态：已核实。

[38] "How is ChatGPT's behavior changing over time?". locator: https://arxiv.org/abs/2307.09009（GPT-4 2023-03 vs 2023-06 在素数判定等任务上变化）。核查状态：已核实。

[39] Horace He, "Defeating Nondeterminism in LLM Inference". locator: https://thinkingmachines.ai/blog/defeating-nondeterminism-in-llm-inference/（temperature 0、1000 次、80 种不同 completion）。核查状态：已核实。

[40] "Lost in the Middle: How Language Models Use Long Contexts". locator: https://arxiv.org/abs/2307.03172（TACL 2024；相关信息在中段时性能下降）。核查状态：已核实。

[41] "Retrieval Augmented Generation or Long-Context LLMs? A Comprehensive Study and Hybrid Approach". locator: https://arxiv.org/abs/2407.16833（资源充足时 LC 优于 RAG；混合策略）。核查状态：已核实。

[42] "Large Language Models Cannot Self-Correct Reasoning Yet". locator: https://arxiv.org/abs/2310.01798（内在自纠在推理任务上难以提升）。核查状态：已核实。

[43] "Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena" + "LLM Evaluators Recognize and Favor Their Own Generations". locator: https://arxiv.org/abs/2306.05685; https://arxiv.org/abs/2404.13076（>80% 人类一致度；position/verbosity/self-enhancement bias）。核查状态：已核实。

[44] "Knowledge Conflicts for LLMs: A Survey". locator: https://arxiv.org/abs/2403.08319（context-memory/inter-context/intra-memory 三类冲突）。核查状态：已核实。

[45] "Progent: Securing AI Agents with Privilege Control". locator: https://arxiv.org/abs/2504.11703。核查状态：修正（0% ASR 仅来自 Manual Approval；Auto-Deny 是自动方案中最高安全，但没有 0% 数字；v1 标题与 v3 不同）。

[46] "AgentPoison" + "PoisonedRAG". locator: https://arxiv.org/abs/2407.12784; https://arxiv.org/abs/2402.07867（poison rate <0.1%、平均 ASR >80%；知识库污染）。核查状态：已核实。

[47] "Turning Almost Nothing into a Supply Chain Compromise of Angular with GitHub Actions Cache Poisoning". locator: https://adnanthekhan.com/posts/angular-compromise-through-dev-infra（cache restore key 设计、跨 workflow 执行）。核查状态：已核实。

[48] "CodeHalu: Investigating Code Hallucinations in LLMs via Execution-based Verification". locator: https://arxiv.org/abs/2405.00253。核查状态：已核实。

[49] "A Survey on Truth Discovery". locator: https://arxiv.org/abs/1505.02463（来源可靠性加权；多数票在来源不等权时出错）。核查状态：已核实。

[50] "From Local to Global: A Graph RAG Approach to Query-Focused Summarization" + LazyGraphRAG. locator: https://arxiv.org/abs/2404.16130; https://www.microsoft.com/en-us/research/blog/lazygraphrag-setting-a-new-standard-for-quality-and-cost/（LazyGraphRAG 索引成本约全量 GraphRAG 的 0.1%，与向量 RAG 同量级）。核查状态：已核实。

[51] Cognition, "Don't Build Multi-Agents". locator: https://cognition.com/blog/dont-build-multi-agents。核查状态：修正（原文没有「传话游戏」比喻；Flappy Bird 例子说明子 agent 之间隐式决策丢失；主张单线程线性 agent）。

[52] "Can LLMs Express Their Uncertainty? An Empirical Evaluation of Confidence Elicitation in LLMs". locator: https://arxiv.org/abs/2306.13063（Miao Xiong 等，ICLR 2024；黑盒 verbalized confidence 平均 AUROC 0.522；白盒 len-norm-prob（Top-K）0.605；差距窄）。核查状态：修正（原 locator 2404.13076 是另一篇“LLM evaluators favor their own generations”，AUROC 归属按 2306.13063 的摘要/§B.1；不要写成白盒 0.522/黑盒 0.605）。

[53] RFC 9111, "HTTP Caching". locator: https://www.rfc-editor.org/rfc/rfc9111.html（freshness_lifetime/current_age、If-None-Match/If-Modified-Since、304、must-revalidate）。核查状态：修正（RFC 9111 正文没有 `stale-while-revalidate`；该指令来自 RFC 5861 扩展，本文不使用）。

[54] Git, "git-status Documentation". locator: https://git-scm.com/docs/git-status（HEAD/index/worktree 比较；XY 状态；untracked/ignored 语义）。核查状态：已核实。

[55] A. Mokhov, N. Mitchell, S. P. Jones, "Build Systems à la Carte". locator: https://www.microsoft.com/en-us/research/uploads/prod/2018/03/build-systems-a-la-carte.pdf（ICFP 2018, PACMPL 2(ICFP) Article 79; JFP 30, e11, 2020；mtime 可被欺骗）。核查状态：已核实。

[56] N. Mitchell, "Shake Before Building: Replacing Make with Haskell". locator: ICFP 2012, ISBN 978-1-4503-1054-3；本地论文 `/tmp/kiana_papers/28wad4.txt`（动态依赖、early cutoff §2.3.3、`strace` 追踪 §5.1、inotify 无法判断存在性检查 §7.4）。核查状态：已核实。

[57] T. J. Green, G. Karvounarakis, V. Tannen, "Provenance Semirings". locator: `/tmp/kiana_papers/prov.txt`（PODS'07, June 11-14, 2007, Beijing；K-relations、why/how provenance、provenance 多项式）。核查状态：已核实。

### 附录：未核实来源（不支撑任何决策）

| 编号 | 来源 | 未核实原因 | 处理 |
|---|---|---|---|
| U1 | Nx 缓存/affected 文档 | 本轮未纳入核查清单，未逐条核对 | 未使用；若后续需要受影响任务子集，再补核查。 |
| U2 | FActScore 论文 | 本轮未核实存在性与数字 | 未使用；原子事实评测可由 CodeHalu/自建测试替代。 |
| U3 | Graphiti 文档站（docs.getzep.com） | 部分页面 404，无法稳定引用 | 只用论文与本地代码，不用文档站。 |
| U4 | Cursor "TTFF" 指标说法 | 原文指标名为 time-to-first-query | 已在 [14] 修正，不采用 TTFF。 |
| U5 | dbt「上次成功运行 manifest」说法 | 原文是 `--state`/`DBT_ENGINE_STATE` 指定，不保证上次成功 | 已在 [13] 修正，不采用旧说法。 |
| U6 | 「事实级增量失效可直接提升编码任务」 | 没有找到直接研究；只能由第 10 节评测验证 | 作为假设，不引用为结论。 |

---

**一句话总结：** 事实图不是「再做一个 Git」，而是把「事实依赖了什么、对哪个版本有效、何时被谁知道、被哪个未执行决策引用」变成可追加、可失效、可复核的账本；它的价值只有在「局部失效准确 + 执行前复核 + 成本可控」三者同时成立时才成立，因此最大风险不是性能，而是**未观测依赖让系统自信地使用错误事实**。

