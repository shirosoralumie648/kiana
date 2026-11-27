# 28 Work 组合关系与去重合并

> 模块 id：`work-portfolio`。定位：Work 之间的“关系与声明层”。它回答“这两个 Work 是不是同一件事、B 是否依赖 A 的产物、能否合并/拆分、哪些 Work 互斥”，但不决定“谁先跑”。一句话边界：**portfolio 只产出关系、声明与冲突证据；Work 状态归账本，排队与优先级归调度器，验收归验收门。**

## 职责与边界

### 负责

1. **跨 Work 关系**：成对互反的 `blocks/blocked_by`、`duplicates/duplicated_by`、`clones/cloned_by`、`relates_to`、`shares_resource`、`merged_into/merged_from`、`split_from/split_into`、`succeeded_by/succeeded_from`。关系带声明者、来源、状态、有效期与绑定版本。
2. **重复/重叠检测**：用规范化的对象键（仓库、分支、仓库内路径、PR、部署、账号、产物 digest）与声明模式做确定性判定，不用 objective 文本相似度做权威判定。
3. **外部对象声明与冲突发现**：同一 repo/branch/PR/deployment/account 被多个 Work 声明时，输出 `compatible / conflict / merge_candidate / unknown` 四态及证据。
4. **跨 Work 依赖与失效**：依赖绑定上游验收产物版本；上游被拒绝、重规划、超预算或产物变化时，重算下游 eligibility，给出 `wait / needs_replan / blocked` 证据，但不直接改下游状态。
5. **Work 合并与拆分**：合并产生新 `work_uid` 并引用原 Run；拆分产生新 `work_uid` 子 Work 并归档父 Work；两者都保留谱系、证据指针与预算归属。
6. **portfolio 读模型与分组**：按 `work_uid` 聚合账本与声明，提供带 watermark 的 `PortfolioSnapshot`；按 repo、外部对象、关系分量、阶段、owner 分组；分组只用于展示。
7. **给调度器的输入**：只输出 `ConflictConstraintSet`（资源互斥组、依赖 eligibility、不完整 scope），不输出优先级、排队顺序、`blocked` 布尔值或 victim。
8. **用户 portfolio 操作**：pin/unpin、deadline、归档/取消归档、合并/拆分请求；pin/deadline 是用户视图覆盖层，归档是账本命令，均不绕过 work-ledger。

### 不负责

- 跨 Work 的优先级、公平性、资源仲裁（work-scheduler）。
- 单个 Work 的状态机、`work_uid` 分配、Run 归属（work-ledger）。
- 对话焦点、时间线与上下文投影（conversation-focus / context-compiler）。
- 单个 Work 内部的任务图与写冲突边（plan-task-graph）。
- 跨 Work 资源池、配额与预算记账（work-scheduler / budget-governor）。
- 验收裁决与组合树验证（acceptance-gate）。portfolio 只组织候选成员与版本，不盖章。

### 三条硬边界

1. **不持 Work 事实**：生命周期、验收状态、`activeRunId`、Run 归属只来自 owner 账本。portfolio 快照中的 Work 节点是投影，带 `source` watermark，可全量重建。
2. **不做第二套优先级**：portfolio 不存 `priority`、`effective_priority`、`blocked`、`queue_rank`。任何“谁先跑”都由调度器在读取约束集后决定；共享资源的优先级继承/ceiling 也在调度器侧计算。
3. **不做第二套验收**：合并后的 Work 必须在组合版本上重新验收；原 Work 的 `accepted` 不得复制给合并 Work。组合候选与合成树验证归 acceptance-gate。

### 六个关键问题的落点

| 问题 | 结论 | 决策 |
|---|---|---|
| 目标重叠、产出同一文件或同一外部对象如何检测？谁决定合并/排队/只读引用？ | 规范化资源键 + 锁模式 + 观测读写集；portfolio 给证据，PM 提议，用户/策略批准，调度器排队 | D3、D4、D13 |
| 跨 Work 依赖如何表达与失效？A 被拒绝/重规划/超预算后 B 怎么办？ | 依赖绑定上游验收 subject digest；early cutoff；无效则 `needs_replan`；A 有外部副作用时先补偿再解除 | D5 |
| 合并/拆分如何迁移 work_uid、runs、证据、验收、预算？拆分是否等价于 fork_copy？ | 一律新 `work_uid` + lineage；Run 不迁移（W5）；证据指针复制；验收在组合版本重做；预算不自动合并。拆分不是 fork_copy | D7、D8 |
| portfolio 读模型与单 Work 详情、work_graph 如何一致？跨 principal/租户如何隔离？ | 按 `work_uid` 聚合账本；watermark + `incomplete`；分组不是授权；租户分区、claim 最小暴露 | D11 |
| 与 work-scheduler 的边界？ | 只输出约束集；优先级、victim、ceiling 全归调度器 | D6、D12 |
| pin、截止时间、归档如何映射而不绕过账本？ | pin/deadline 是 per-principal 覆盖层；归档是账本命令；都不能绕过 claim 与 W1/W6 | D10 |

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的

| 用户想法 | 出处 | 在本模块的落点 |
|---|---|---|
| 外在始终是同一个助手，内部围绕多个可持续 Work 组织执行；多个 Agent 要避免重复劳动 | 对话记录 1653 行；设计想法总览 | 跨 Work 关系与去重；同一助手视角下只展示相关 Work，不切换焦点 |
| B 和 C 可以并行；按交付物并行、先冻结接口 | 对话记录 1637、2537 行 | 只在资源声明互斥且各自可独立验收时给 `parallel_ok`；同路径不同分支标 `merge_candidate`，默认仍串行 |
| PM 决定下一步、哪些能并行、缺什么事实、验收标准；可开一层 Sub-PM | 对话记录 2470 行；设计想法总览 | portfolio 提供候选、冲突与依赖证据；并行/合并由 PM 提议，不自动执行；拆分深度受配置约束 |
| 组合工作即使 Git 无冲突，也要在组合版本上验收 | 设计想法总览 §3、§4；对话记录 2644、2647、2651 行 | 合并产生新 Work，走 `ComposedCandidate` 组合验收；路径不重叠但同属一个交付批次也要组合验收 |
| 先证明 PM + 单 Worker；评测比较单 agent / PM+单 Worker / PM+按需并行 | 对话记录 2518–2522、2644–2651 行 | 验证与评测按三臂设计，portfolio 做 on/off 消融，不以省 token 为主指标 |
| 事实带版本、按依赖失效；提交不等于验收 | 设计想法总览 | 关系与 claim 绑定版本；上游版本变化使旧关系/验收 `stale`；合并/拆分后重新验收 |
| 同一 Work 只有一个可写权威；fork 默认新 uid | 设计想法总览；WORK-DOMAIN-MODEL W1/W3 | 跨 owner 不写对方账本；合并/拆分一律新 `work_uid` |

### 调研新增的（用户没有直接提，但由证据推出）

| 新增想法 | 依据 |
|---|---|
| 关系采用成对互反词表，带 source/state/有效期，而不是自由文本或单向边 | [19][13][17][38] |
| 资源声明用 Gray 多粒度锁模式（NL/IS/IX/S/SIX/X）与规范化对象键，不用 objective 相似度 | [31][16][41][43] |
| 冲突分四态，`unknown` 默认按冲突处理；只有危险结构/直接互斥才硬冲突 | [32][30][33][42] |
| 依赖绑定上游验收 subject digest，支持 early cutoff 与 re-admission | [35][9][38] |
| 阻塞是调度时刻从一致快照计算的纯函数，不入库；环检测需 epoch 复核 | [32][51][22] |
| 合并/拆分用新 `work_uid` + lineage 指针，Run 不迁移；可 unmerge | [15][24][11][39][1] |
| 外部对象身份用 provider id / repo common_dir / digest，不用路径字符串 | [16][29][9] |
| 读模型是从账本聚合的 dataflow 投影，带 watermark 与不完整标记 | [36][52][10] |
| pin/deadline/display 是用户覆盖层，archive 是账本命令 | [11][21][1] |
| 组合验收用 merge queue 式“组合集合”语义，成员变化整批失效 | [18][9][6] |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 / 机制 | 可借鉴 | 不适用之处 |
|---|---|---|
| open-swe merge queue [9]：PR 依赖 + `request_key` 幂等 + 准入绑定 head/base/policy | 关系/准入不能是一次性扫描结果；同一对象一个活跃 claim；依赖图 DFS 环检测；批内依赖消解 | 只处理同仓库同队列的 PR；没有部署、账号、跨仓库依赖；准入是 PR 专用流程 |
| open-swe projects [10]：project 只是命名文件夹，读权限由 thread 自己决定 | 分组是读模型，不是授权；允许悬空分组；跨会话只聚合引用 | project 不提供关系、依赖、冲突或合并语义；一个 repo 只能属于一个 project |
| open-swe succession + per-user pins [11]：`succeeded_by` 指针；pin 有序列表独立存储 | 合并/拆分用 lineage 指针；旧对象保留可查；pin 不改对象本身 | 只换 thread 上下文；不迁移证据、验收、预算；pin 不参与资源互斥 |
| open-swe source_context [12]：可绑定 Linear/GitHub issue 与 PR，但同一 issue 的第二次 session 是“新对话” | 反证：成熟产品默认不按外部对象去重；Kiana 必须自建声明表并主动报冲突 | 绑定字段不是唯一键；没有重复检测 |
| Claude Code Task [13]：`blocks/blockedBy` 双向物化，claim 时返回 `blockedByTasks` | 依赖按 Work 可直接查前驱/后继；开工检查返回具体阻塞者；检查是 advisory | 只在单会话任务文件内；没有跨会话身份、资源 claim、验收版本 |
| Claude Code worktree [14]：每个子 agent 独立 worktree，无跨任务冲突发现 | 反证：隔离只是把冲突推迟到组合时；portfolio 必须声明 repo/branch/path 共享 | 不检测两个 agent 改同一文件；不记录外部对象声明 |
| DBOS fork/rewind [15]：fork 新 ID + `forked_from`，rewind 保留 ID；幂等键 | 拆分/重跑默认新 `work_uid`；“原地重跑”与“分叉新 Work”必须区分；重复请求返回已有结果 | 只处理 workflow 执行状态与 checkpoint；没有验收、证据、预算语义 |
| Codex `RepositoryIdentity` [16]：`common_dir + relative_cwd + primary_root`，反向链接校验，拒绝 symlink `.git` | 仓库身份跨 worktree 稳定；路径只作展示；同一仓库不同 checkout 不误判为不同资源 | 只覆盖本地 Git；远程 fork、PR、部署、账号需要自己的 provider id |
| Graphiti `EntityEdge` [17]：`valid_at / invalid_at / expired_at` | 关系是带有效期的事实；事务时间与事实时间分离；soft deadline 不等于 invalid | 只是知识图谱事实，没有阻塞、排队、验收语义 |
| GitHub merge queue [18]：`merge_group` 组合版本上重跑必需检查，失败移出并重建组 | 组合验收必须绑定真实合成版本；成员/base 变化使整组证据失效；独立验收不等于组合可落地 | 只覆盖单仓库 PR；GitHub 原生没有按小时合并上限（原调研“每小时 1–100”已核查否定） |
| Jira issue link types [19]：成对正/反向词表，建链接不改工作流状态 | 固定关系词表 + 反向名；关系是声明，不是状态迁移；UI/查询不会出现单向孤儿 | 不提供执行、阻塞检查或版本绑定 |
| Temporal ParentClosePolicy [20]：父关闭默认 TERMINATE 子；可按 child 配置 | 依赖不等于生命周期从属；默认不因一个 Work 关闭而终止依赖方；级联必须显式策略 | Workflow 引擎语义；不适用于跨 Work 交付依赖 |
| Temporal WorkflowId / namespace [21]：同 namespace 内 Open 执行唯一；复用策略显式；跨 namespace 隔离 | claim 唯一性必须带作用域与复用策略；不同租户的同名对象不冲突；已关闭 Work 的同对象再认领需显式策略 | 只定义 ID 作用域，不定义资源冲突或验收版本 |
| Argo synchronization [22]：声明 mutex/semaphore，等待队列与优先级在锁实现里 | portfolio 只声明互斥键与成员，不实现排队；等待顺序归调度器 | 等待队列的 priority 排序在锁实现内，若照搬会形成第二优先级系统 |
| Linear project dependencies [23]：只画依赖连线、标红违规，不自动级联 | 依赖声明与违规可视化放 portfolio；不自动改状态 | 只展示不执行；Kiana 必须在准入与验收前消费冲突，而不是只画红线 |
| Sentry merge issues [24]：合并成组、保留原指纹、可 unmerge；合并只在分组层 | 合并是可逆分组 + 指针；保留原身份与历史；不删除原对象 | 只处理 issue 分组，不涉及 Run、验收、预算；不能直接照搬“合并即完成” |
| GitHub issue dependencies / sub-issues [25]：声明式 Blocked by/Blocking，无自动级联；sub-issue 最多 8 层 | 依赖是用户/agent 声明，完成判定在查询时做；层级深度要设预算 | 只有同仓库 issue；不跨仓库、不影响 merge queue；无资源 claim |
| Kubernetes DRA ResourceClaim [26]：多个 Pod 引用同一 claim 即共享；DRA 不支持抢占 | 共享通过“引用同一 claim 对象”表达；资源不足时等待，不抢占 | 设备分配语义；claim 生命周期与 Pod 绑定，不是 Work 级声明 |
| Terraform state locking [27]：写 state 前取锁，拿不到即中止；force-unlock 需 lock ID 并警告多写者 | 执行侧单写者锁；强制解锁必须留审计；portfolio 不提供绕过入口 | 该文档只说明输出 lock ID，不承诺报出持锁者信息；锁不覆盖 Work 关系 |
| Bazel hermetic actions / stable inconsistency [30]：动作只使用声明输入/输出；无 sandbox 不保证 hermetic | 声明是下界不是全集；无法证明无冲突时输出 unknown/conflict；用 workspace fingerprint 兜底 | agent 工具天然非 hermetic（网络、环境、时间、未声明文件），不能把声明当完整写集 |
| Noria [36]：partially-stateful dataflow，状态可驱逐并从上游重建；在线改图 | portfolio 读模型应按 work_uid 聚合、可全量重建、可增删分组；节点只由账本推导 | 查询引擎优化；不能解决 Work 授权、验收或冲突语义 |

## 研究证据（支持 / 反面，分开列）

### 支持

- **多粒度锁给出可判定的声明兼容矩阵**：Gray 等把锁建模为 NL/IS/IX/S/SIX/X，上层意向锁、叶上 S/X，加锁自根向叶、释放自叶向根；树退化为 DAG 时需锁全部祖先，并证明与叶子级两阶段锁等价。这适合把“只读引用 / 写文件 / 写整仓 / 部署环境”统一成 claim。[31]
- **SSI 的 dangerous structure 说明不必按两两重叠判冲突**：只有 `T1 --rw→ T2 --rw→ T3` 且 T3 最先提交的结构才中止；SIREAD 谓词锁用于发现 phantom，摘要会带来假阳性。本文只采用其机制，不采用原调研中错误的吞吐/失败率数字（核查已判定原数字段落为 wrong，并给出修正）。[32]
- **verifying trace + early cutoff 适合版本绑定依赖**：构建系统记录“上次实际用了哪些依赖值及哈希”；依赖结果未变时停止向上传播；scheduler 有 topological/restarting/suspending 三种。跨 Work 依赖因此应绑定 subject digest 而不是“A 完成”布尔值。[35]
- **读模型可以是 partially-stateful dataflow 投影**：Noria 的状态可驱逐并从未改动上游重建，支持在线改图；读模型不应成为第二份权威。[36]
- **版本化观察与资格判定**：Concord 把 observation 绑定来源、检测源变化并按策略 refresh/annotate/suppress；TRACE 把重入当作 eligibility 决策，对账 departure checkpoint 与缺席期间的更新；SCH 把 state 与 evidence 分离、证据按需恢复。这三者共同支持“关系带有效期/资格，证据用指针而非摘要”。[37][38][39]
- **组合版本验收有产品先例**：GitHub merge queue 把 PR 与最新 base、队列前项组成 `merge_group` 重跑必需检查；某项失败则移出并重建组；open-swe merge queue 进一步把准入绑定 head/base/policy 并在依赖图上做 DFS 环检测。[18][9]
- **lineage 用新 ID/指针而不是原地改身份**：DBOS fork 生成新 workflow ID 并写 `forked_from`；Sentry 合并保留原指纹、可 unmerge；open-swe succession 用 `succeeded_by` 指针。合并/拆分应同样保留原对象与历史。[15][24][11]
- **分组不是授权**：open-swe 明确 project 只是命名文件夹，“谁能读某个 thread 由 thread 自己决定”；Kubernetes 多租户文档也说明 namespace 不覆盖 cluster-scoped 资源、RBAC 仍必需（原调研的“光谱式/不是安全边界”措辞已按核查修正）。[10][28]
- **声明与状态迁移应分离**：Jira link type、GitHub issue dependency、Linear project dependency 都只声明关系，不自动改工作流状态或自动完成对方；Kiana 需要比它们多走一步：在准入与验收前消费这些声明。[19][23][25]
- **执行侧单写者锁必须保留**：Kubernetes DRA 多 Pod 引用同一 claim 即共享、资源不足只能等待不抢占；Terraform 写 state 前取锁、force-unlock 需 lock ID 并警告多写者。portfolio 的 claim 是准入约束，不是替代执行侧锁。[26][27]
- **Workflow ID 的唯一性必须带作用域与复用策略**：Temporal 同 namespace 内 Open 执行唯一，关闭后复用由 WorkflowIdReusePolicy 决定，不同 namespace 可同名。portfolio 的 claim 键必须带 tenant/workspace，不能全局同名即冲突。[21]
- **验收必须绑定 subject digest 与 verifier 身份**：SLSA provenance 用 digest map 标识 subject，`builder.id` 单独决定 Build level；只写“tests passed”不足以复用验收。[29]
- **读模型不能与写模型双写**：transactional outbox 说明数据库与消息/第二存储无法原子双写，正确做法是同事务写 outbox 再投递、消费端幂等。portfolio 的声明必须跟随声明者账本，不另起全局可写副本。[52]
- **声明只是下界**：Bazel 的 hermetic action 只使用声明输入/输出；无 sandbox 时不保证 hermetic；稳定不一致说明重跑也可能不恢复一致。agent 的 bash/工具调用不 hermetic，因此路径/资源声明不能当完整写集，必须有 workspace fingerprint 与观测写集兜底。[30]

### 反面

- **多 Agent 的协调成本可能吞掉并行收益**：Scaling Agent Systems 在 260 个配置、6 个 benchmark、5 种架构、3 个模型家族上观察到相对单 Agent 从 +80.8%（可分解金融推理）到 −70.0%（顺序规划）；Anthropic 多 Agent 研究系统约 15× chat token，编码任务真正可并行的部分少。portfolio 不能默认拆并行，必须暴露耦合度与成本。[40][54]
- **拆分丢失隐式决策**：Cognition 指出 subagent 只拿子任务会丢失早先 tool call 与本地选择，“Actions carry implicit decisions, and conflicting decisions carry bad results”。拆分必须携带继承快照，合并冲突要回到 re-plan，不能自动选一方。[53]
- **行业默认不做跨任务去重**：open-swe 同一 issue 的第二次 session 被明确为“new conversation”；Claude Code worktree 隔离但不做跨 agent 文件/分支重叠检测。说明“外部对象声明 + 主动冲突发现”不是成熟产品的默认能力，需要自建并实证误报率。[12][14]
- **LLM 相似度判定不稳定**：LLM-as-a-Judge 有 position/verbosity/self-enhancement 偏差，调换候选顺序就能系统性改变排名。objective 相似度只能排序候选，不能作为“已去重”的证明。[43]
- **Git 干净不等于语义正确**：Diff3 即使两边修改“well-separated”也不保证无冲突合并，且不幂等、不稳定；SAM 在 51 个真实 merge 场景、28 个语义冲突中，最佳配置只检出 9 个。组合验收必须在合成树上重跑，不能靠“无文本冲突”。[33][42]
- **多 Agent 失败模式直接命中本模块**：MAST 在 1600+ 轨迹上归纳 14 种模式，包括 step repetition（重复已完成步骤）、information withholding、ignored other agent's input、no/incomplete verification。PM/Worker 自报的“我没重复”“我依赖 W3”不可靠；关系必须从可观测产物派生，自报只作 hint。[41]
- **依赖声明容易变成过期展示**：Linear 与 GitHub issue 依赖都只展示、不自动级联、解除需手动；如果不在准入/验收时重算，依赖会长期停留在“看起来阻塞/看起来完成”。[23][25]
- **陈旧证据有害，但删光也错**：When Retrieval Hurts 显示 stale-only 检索会显著增加过期 API 引用；完全不给检索又会降低通过率。旧关系/证据应降为 historical + stale，不参与当前判定，但保留可审计。[47]
- **省 token 不是结果**：Beyond Token Savings 与 The Complexity Trap 都表明压缩/摘要策略即使 token 降低，成功任务子集也可能变化、运行时间反而增加。portfolio 评测不能以“去重节省 token”为主指标。[48][49]
- **分组字段不是隔离边界**：Kubernetes 多租户文档说明 namespace 不覆盖 CRD、StorageClass、Webhook 等 cluster-scoped 资源，RBAC 与数据面隔离必须单独做。portfolio 的 group key 不能代替授权。[28]
- **两套优先级会产生优先级反转与幻影死锁**：高优先级 Work 等低优先级 Work 持有的共享资源时，中优先级任务会抢占持锁者；分布式 wait-for 图因消息延迟会产生 phantom deadlock。portfolio 若存 `blocked` 或 `effective_priority` 就会制造第二套判定。[50][51]
- **无外部反馈的自我纠错不可靠**：模型难以仅凭自身修正推理，性能有时下降。“提出合并/拆分的一方自己复核并宣布正确”不能作为门禁；需要确定性守恒检查或组合验收。[44]
- **直接证据缺口**：没有找到 Work 级重复/重叠检测的 precision/recall 基准，也没有“合并两个已完成 Work 并迁移验收/证据/预算”的产品先例；这些属于未核实事项（见文末附录），只能作为设计推断，不能作为已证实结论。

## 设计决策（D1, D2...）

### D1. 事实分权：Work 事实归账本，关系/claim 跟随声明者账本，读模型只做投影

- **决策**：portfolio 不设全局可写“关系数据库”，也不复制 Work 状态。具体：
  1. 生命周期、验收、`activeRunId`、Run 归属只来自 owner 的 `WorkRecord`/journal；
  2. 关系与资源 claim 作为**声明**写进声明者自己的 `WorkHeader`（账本 v3 新增字段，见 D14），不写对方账本；跨 Work 的联动只通过读取与派生；
  3. 合并的 `merged_from`、拆分的 `split_from` 写进新 Work / 子 Work 的 header，与 Work 创建同一次账本事务，保证 lineage 不会因崩溃丢失；
  4. `PortfolioSnapshot` 按 `work_uid` 聚合所有调用者被授权读取的账本，带每本账的 watermark；每个 Work 节点带 `source`，可全量重建；
  5. pin/deadline/展示分组是 per-principal 的 `kiana.portfolio_user_state` 覆盖层（v1），不是 Work 事实，不参与账本重建。
- **理由**：每个事实只有一个权威写入点。跨 owner 写对方账本会违反 W1/W2；全局 registry 既会制造第二写源，也会把跨租户数据混在一起。lineage 必须与 Work 创建原子，否则崩溃后会出现“有合并 Work、没合并来源”。读模型可以重建，因此允许缓存但不允许成为事实来源。
- **依据**：[1][2][3][34][52][10][11]
- **反面证据与应对**：读模型可能滞后于账本。应对：快照携带 `watermarks` 与 `incomplete`；调度器/验收门使用快照前必须校验 watermark 未前进，前进则重读。跨 owner 声明可见性有限：claim 只暴露对象键/模式/holder `work_uid`，不暴露 objective 与证据内容；不同租户不互相扫描。账本扫描成本高：按 tenant/workspace 缓存并增量重建，准入只读索引。
- **被否决的备选**：(a) 建一个全局 portfolio 数据库存关系与 Work 副本——第二权威、授权复杂、崩溃时双写不一致；(b) 把关系写进双方账本——跨 owner 双写、可能违反 W1；(c) 只在内存计算关系——重启丢失、准入不可复现；(d) 把 Pin/Deadline 写进 WorkHeader——把用户视图偏好混进 Work 事实。

### D2. 关系是带来源与有效期的成对词表，不是状态迁移

- **决策**：
  - 固定 `RelationKind` 词表并为每类定义反向名（见数据结构）；存储只存有向边，反向边在查询/快照中派生，不写入对方账本。
  - 每条关系带 `source`（`declared / observed / derived`）、`state`（`proposed / confirmed / refuted / stale / historical`）、`valid_from / valid_until`、`binding`（版本）与证据 locator；`declared_by` 记录 principal 与 Work。
  - 只有 `observed` 或 `confirmed` 关系参与执行门禁；`proposed` 只用于提示与候选排序。跨 owner 的互反类关系（duplicates/shares_resource）默认 `proposed`，需要目标 owner 在自己的账本中确认；`blocks` 是依赖者对自身的约束，声明即可生效，不需要上游确认。
  - 关系不自动改 Work 状态、不自动关闭/解锁/归档；消费方在准入与验收时查询。
  - 关系有效期绑定账本 watermark；上游版本、对象版本或成员变化时置 `stale`，不静默沿用。
- **理由**：成对词表避免 UI 与查询出现单向孤儿；来源字段阻止 PM/Worker 自报成为权威；跨 owner 不写对方账本，符合 W1/W2；有效期让“关系失效”成为可审计事件而不是布尔翻转。
- **依据**：[19][13][17][38][41][1][2]
- **反面证据与应对**：自报关系可能漏报、误报、忽略他人输入（MAST）；应对：自报只 `proposed`，执行门禁要求 observed/confirmed，且 observed 从运行产物派生。反向边派生可能导致查询不一致；应对：`RelationKind::inverse()` 单元测试穷举、同一关系只存一份。跨 owner 确认可能长期缺失；应对：同 owner 自动 `confirmed`，跨 owner 降级为提示，不阻塞自身（`blocks` 除外，因为约束的是声明者自己）。
- **被否决的备选**：自由文本 link；单向边；关系即状态迁移（像工作流那样自动推进）；LLM 自动确认关系；把 `duplicates` 当作自动合并命令。

### D3. 去重与资源声明用规范化对象键 + Gray 锁模式，不用 objective 相似度

- **决策**：
  - `ObjectKey { scope, provider, kind, canonical }`，`scope = (tenant, workspace)`。规范化规则：
    - `Repo`：优先 provider 的数值 repo id；否则规范化 remote（小写 host、去默认端口、去 userinfo、去尾部 `.git`/`/`）；本地无 remote 时用 `RepositoryIdentity.common_dir`；`primary_root`/物理路径只作展示。
    - `Path`：`repo_key + 规范化仓库内相对路径`（拒绝 `..`、绝对路径、NUL；按字节大小写敏感，展示保留原样）。
    - `Branch`：`repo_key + 规范化 ref 名`（`refs/heads/` 可选，`HEAD` 不解析为具体分支）。
    - `PullRequest`：`provider + repo_key + number`。
    - `Deployment`：`provider + target/env + account`。
    - `Account`：`provider + account_id`（不用邮箱/用户名做键）。
    - `Artifact`：`digest`（sha256/gitCommit）。
    - `Worktree`：`repo_key + 规范化路径`。
  - `ResourceClaim { key, mode, holder{work_uid, run_id}, intent, domain, version, state, lease_until? }`，mode 为 `NL/IS/IX/S/SIX/X`。
  - 默认映射：`reference_only` → `IS`（不阻塞写者；需要冻结快照时显式 `S`）；读文件 → `IS`/`S`；写文件 → 祖先 `IX` + 叶 `X`；提交/推送分支 → 分支 `X`（即使写的文件不相交，同一分支只有一个提交写者）；部署/写账号/改 PR → 对象 `X`；整仓快照/镜像 → repo `S`。
  - 同一 Work 对同一 `(key, intent)` 只允许一个 active claim；重复声明幂等返回已有 claim，不重复计数；转移需显式 `TransferClaim` 命令并留审计。
  - 无法解析的对象（坏 remote、坏 glob、未知 provider）→ `Unresolved { raw }` + `Unknown`，不静默丢弃。
- **理由**：规范键让“同一 repo 的不同 worktree/checkout”不会漏检；锁模式让只读引用与写入可区分；分支级 `X` 防止两个 Work 在同一分支上并发提交；provider id 比路径字符串稳定。
- **依据**：[31][16][30][41][43][9]
- **反面证据与应对**：声明天然不完备（agent 工具非 hermetic）；应对：Bazel 式“声明是下界”+ workspace fingerprint（commit + dirty + untracked + config/EffectiveEnv）+ 运行时 `observed_writes` 兜底（D4）。路径/remote 规范化可能误合并不同对象；应对：优先 provider id，冲突时保留 raw 并 `Unknown`，不自动放行。claim 误报会过度串行；应对：在评测中把 hard-conflict precision 作为门禁指标，并对 `unknown` 单独统计。
- **被否决的备选**：objective embedding/LLM 相似度直接判定重复；路径字符串相等；只用一个全局锁；让 PM 声明“我写哪些文件”就作为权威；把 `reference_only` 当成 `S` 导致读阻塞写。

### D4. 冲突四态：compatible / conflict / merge_candidate / unknown；unknown 默认不放行

- **决策**：
  - `OverlapVerdict` 四态：
    - `Compatible`：所有相关 claim 对在锁矩阵下相容，且相关 scope 的声明完整可读。
    - `Conflict { witnesses }`：同一执行域、同键或覆盖关系下模式不相容；或同一分支/PR/部署/账号上存在并发写；或祖先 `S/SIX/X` 覆盖后代写；或祖先 `IX` 与后代 `S/SIX` 冲突。附具体 claim 对。
    - `MergeCandidate { reason, members }`：同一仓库内不同分支/worktree 对同一路径的并发写（物理隔离，可并行，但必须组合验收）；同一外部对象不同版本且都需要进入同一交付；用户声明 duplicates。它**不阻塞**执行，但要求后续组合验收。
    - `Unknown { missing }`：未声明、对象无法解析、账本不可读、版本过期、观测到未声明的写、引用无法解析。默认准入策略 `serialize`（不放行并行写；只读/reference 可继续）；任何 override 记录 `RiskAccepted`，绑定 watermark 并设置过期，不得持久化为默认。
  - **没有声明不等于独立**：只有“声明完整且逐对相容”才是 `Compatible`；缺任何一边的声明就是 `Unknown`。
  - 运行时 `observed_writes` 与声明求并：越界写产生 `ClaimEscalated`；不追溯杀死当前 Run（取消必须显式用 `CancellationToken`），但阻止新 Run 并通知调度器；若与另一个 Work 重叠，双方标 `MergeCandidate`，由调度器决定排队还是继续，portfolio 不取消。
  - 验收时把同一批次成员的 `observed_writes` 求并；若两个成员写同一路径且没有组合验收，acceptance-gate 必须拒绝或要求 `ComposedCandidate`。
  - 硬冲突不决定“合并/排队/引用”；它只提供证据，决策权见 D13。
- **理由**：两两重叠不等于危险结构，但 agent 的物理副作用比数据库事务更脏；用执行域区分“可并行但需组合”与“真互斥”。unknown 必须保守，因为 false-independent（重复做同一对象、双部署、双计费）的代价高于 false-exclusive（本可并行却串行）。
- **依据**：[32][33][42][30][8][9][41]
- **反面证据与应对**：保守串行会降低吞吐；应对：用声明 UX 与默认模板降低 unknown，评测同时报告 false-block 率；若 unknown 长期过高，退回“只对仓库/部署/PR 硬互斥，文件级只提示”，但不把 unknown 改成 compatible。观测写集可能漏读；应对：读侧只用 `S` claim 做快照互斥，普通 `IS` 读不阻塞写。两个 Work 在不同分支写同一文件在组合时仍可能语义冲突；应对：`MergeCandidate` + 组合验收，不自动合并。
- **被否决的备选**：只有 Git 文本冲突才算冲突；任意写集相交即硬冲突（会把不同分支的正常并行全部串行）；未声明即兼容；用 LLM 判断语义重叠；用超时/采样代替一致快照。

### D5. 跨 Work 依赖绑定上游验收产物版本，支持 early cutoff 与 re-admission

- **决策**：
  - 依赖是 `blocks` 关系的一种，绑定 `DependencyBinding { dependent, upstream, required: AcceptedSubject{selector} | Artifact{digest}, on_missing, binding }`。
  - 每次下游 Run 开始、准入、验收前重算 eligibility：
    - 上游当前验收的 subject digest 等于绑定值（或 selector 解析到同一 digest）→ `Satisfied`；
    - 上游仍在运行/等待 → `Pending`；
    - 上游被 replan/重新验收但 digest 未变 → `Satisfied`（early cutoff）；
    - 上游 accepted 但 digest 变了，或上游 rejected → `Invalidated` / `Blocked`，下游得到 `NeedsReplan` 建议；
    - 上游超预算/被暂停 → `Pending { reason: BudgetHeld }`；
    - 上游 rejected 且有外部副作用 → `Blocked { reason: CompensationPending }`，直到补偿 Run 完成或显式接受“部分发生”。
  - portfolio 只返回 eligibility，不直接改下游 `WorkLifecycle`；状态变更由 work-ledger 命令或 PM 发起。调度器在下游不是 `Satisfied` 时拒绝派发（或按策略等待）。
  - 依赖不隐式携带生命周期从属：A 关闭不自动终止 B；需要级联必须显式 `LifecycleDependent` 关系与策略。
  - 默认 `on_missing = Wait`；`NeedsReplan` 需用户/PM 显式选择并记录理由。
- **理由**：绑定 digest 而不是“完成”布尔值，避免上游重规划后下游复用旧结论；early cutoff 避免无意义重跑；saga 语义提醒“拒绝不是没发生”，外部副作用必须先补偿。
- **依据**：[35][9][38][34][20][1]
- **反面证据与应对**：上游 accepted 也可能被撤销；应对：eligibility 每次重算，accepted 记录带 version，撤销即 `Invalidated`。digest 相等但语义变化（例如同 hash 不同环境）不可能，但 selector 可能选错；应对：selector 必须显式、可审计，解析失败即 `Unknown`。没有直接实证“上游拒绝后下游应暂停/重规划/继续”；应对：默认 Wait + 显式 replan，评测比较三种策略，不在无证据时自动继续。
- **被否决的备选**：事件驱动“上游完成自动解锁下游”（等于自动改状态、绕过账本）；存 `delivered=true` 布尔值；把上游证据直接复制为下游已交付；上游 rejected 时自动取消下游。

### D6. 阻塞与环检测：调度时刻的纯函数，一致快照 + epoch 复核，优先级归调度器

- **决策**：
  - `blocked` 不入库，不是 `PortfolioSnapshot` 的字段；它是 `(snapshot, candidate)` 的纯函数，基于同一 watermark 集合的关系与 eligibility 计算。
  - 声明依赖时做 DFS 环检测：自环/多节点环返回 `DependencyCycle { path }` 并拒绝写入；准入时在一致快照上再查一次（防并发声明漏检）。
  - 观察到环先返回 `SuspectedCycle`，用更新的 watermark 再确认后才允许调度器暂停/重排；确认前不取消、不暂停、不自动改状态。
  - 不把检测超时当死锁（与“取消用 CancellationToken、不用超时替代取消”一致）；无法在预算内完成检测就返回 `Unknown`。
  - 快照有任一不可读 scope、watermark 混用或声明未完成 → `Unknown`，禁止据此自动动作；只显示并请求修复。
  - 环成员、资源证据、依赖边交给调度器；victim 选择、优先级继承/ceiling、等待队列全归调度器（D12）。
- **理由**：phantom deadlock 说明异步/不完整观察会误报；阻塞若持久化就会与调度器形成两套判定；epoch 复核把误杀成本降到可接受。
- **依据**：[32][51][22][50][7][3]
- **反面证据与应对**：false positive 仍可能发生；应对：只把确认后的环作为暂停依据，且保留人工 override；false negative 来自不可读 scope；应对：`Unknown` 不放行并显示缺失 scope。调度器可能不实现 ceiling；应对：契约测试强制其处理共享资源等待，否则 portfolio 输出 `Unknown`，不允许高优先级 Work 被无限期卡住。
- **被否决的备选**：持久化 `blocked` 字段；用超时判定死锁；portfolio 选择牺牲者；按创建时间自动取消一方；把 `skipped_sessions > 0` 当成“没有 Work”。

### D7. 合并 = 新 Work + merged_from + 引用原 Run；原 Work 不改写，验收在组合版本重做

- **决策**：
  - 合并是显式命令；产物是**新 `work_uid`** 的 Work，header 写 `merged_from: Vec<WorkUid>`；原 Work 不删除、不改 uid、不合并身份。
  - 原 Work 的 Run **不迁移**（W5）；合并 Work 用 `MergedRunRef { source_work_uid, run_id, role }` 引用原 Run，证据用不可变指针复制，不复制/摘要内容。
  - 合并 Work 的 objective/constraints/acceptance 由 `MergeRequest` 明确给出，不由 LLM 摘要双方 objective 生成；成员原 acceptance 只作为历史，不复制成合并 Work 的验收。
  - 合并前检查：成员均已终态（accepted；非 accepted 需要所有者显式 override 并记录）、无活跃 Run、无未完成的 merge/split、调用者对所有成员有授权、成员 owner 同意（跨 owner 时记录在各自账本）。
  - 成员的 claim 不被合并器改写；合并 Work 新增 claim。源 Work 必须由各自 owner 归档或释放 claim，否则合并 Work 的 claim 会与源 Work 冲突而无法准入。
  - 组合验收：用 acceptance-gate 的 `ComposedCandidate { base_revision, members[(work_uid, run_id, head_sha, artifact_digest)], merge_order, compose_tree_hash }`，在合成树上重跑；任一成员或 base 变化 → 整批 `Superseded`，不得部分接受。
  - 预算：已消耗预算留在原 Work；合并 Work 获得新预算；不自动把双方剩余额度相加。确需转移时由 budget-governor 显式双记账。
  - 可逆：unmerge 只把 `merged_into/merged_from` 置 `historical` 并归档/拒绝合并 Work；原 Work 不受影响。若合并 Work 已产生外部副作用，按 saga 补偿，不能假装回滚。
  - 若两个 Work 的 objective 相同、产物 digest 相同且无组合交付需求，不创建合并 Work，只标 `duplicates` 并建议归档其一（用户/策略决定）。
- **理由**：身份不可变是审计与回滚的前提；Run 不迁移是 W5 的硬约束；组合验收解决“Git 干净但语义错误”；预算不自动合并避免重复计数。
- **依据**：[15][24][39][46][1][6][18][52]
- **反面证据与应对**：合并后重新验收成本高；应对：只有需要单一组合交付时才合并，同 objective 无资源交集只做 duplicates 提示。合并可能掩盖某一方失败；应对：保留原验收历史与证据指针，组合验收独立裁决，评测检查 subset shift。跨 owner 合并的授权复杂；应对：成员 owner 同意记录在各自账本，缺少同意即拒绝。
- **被否决的备选**：原地把 A 改成合并结果（违反身份/W6/审计）；把 Run 搬到新 Work（违反 W5）；复制 A/B 的 accepted 给合并 Work（版本污染）；用 LLM 摘要生成合并 objective；自动合并所有 duplicates。

### D8. 拆分 = 新 Work(s) + split_from + 决策继承快照；不是 fork_copy，Run 不迁移

- **决策**：
  - 拆分产生 N 个新 Work，各自新 `work_uid`，header 写 `split_from = parent_uid`；父 Work 在同一次账本事务中归档（可恢复，不删除，符合 W6），且要求无活跃 Run。
  - 子 Work 携带 `InheritanceSnapshot { parent_version, objective, constraints, acceptance, confirmed_facts, decisions, open_questions }`，不只给一句子 objective；这是为了避免 Cognition 指出的“子 agent 丢失隐式决策”。
  - 子 Work 的写范围必须两两不相交（按 D3 的 claim 检查）；每个子 Work 必须有独立验收标准；否则 `SplitRejected { reasons }`。
  - 子 Work 的 Run 从零开始；父 Run 不复制、不移动；证据指针复制后必须在新 subject 版本上重新准入（TRACE 式 re-admit），不能直接当作已有效。
  - 预算：父已消耗保留；子 Work 新分配；显式转移只走 budget-governor 双记账。
  - 拆分不是 `fork_copy`：fork_copy 是“同一目标复制一份独立尝试”；拆分是“把一个目标的交付物分区成多个可独立验收的 Work”。两者共享“新 uid + lineage + Run 不迁移”的身份原语，但拆分有 N 个子 Work、写范围分区、父归档与继承快照。
  - 拆分深度与子数量有上限（配置），默认不超过一层 Sub-PM；超过需显式策略。
  - unsplit：只有子 Work 尚未 accepted、无不可逆外部副作用时才允许；把 `split_from/split_into` 置 historical、子 Work 归档、父 unarchive；否则要求补偿。
- **理由**：拆分若原地改父 Work 会破坏审计与 W5；若不给继承快照，子 Work 会重复决策或产生接口分歧；写范围不分区等于制造并行冲突。
- **依据**：[15][53][39][38][1][3][25]
- **反面证据与应对**：拆分增加协调成本（Scaling Agent Systems 显示多 Agent 可能负收益）；应对：默认不拆，只有“可分解 + 资源不相交 + 独立验收”三条同时满足才允许；评测报告拆分前后独立验收率而非只看速度。子 Work 可能偏离父决策；应对：继承快照 + `divergence` 记录，合并冲突回到 re-plan。
- **被否决的备选**：原地拆分父 Work；把父 Run 分给子 Work；复制父验收；不给继承快照只给子 objective；按 objective 相似度自动拆；拆分后父 Work 继续可写。

### D9. 外部对象身份与版本绑定：同一对象不同版本是“相关”不是“同一”

- **决策**：
  - 每个 claim/relation 可带 `VersionBinding`：
    - `Commit { sha }`、`BranchTip { sha, base }`、`PullRequest { head_sha, base_sha, provider_updated_at }`、`Deployment { revision, etag }`、`Account { updated_at, credential_id }`、`Artifact { digest }`、`WorkspaceFingerprint { commit, dirty_hash, untracked_hash, config_hash, env_hash }`。
  - 比较同一对象时先比较版本：`head_sha`/`digest`/`revision` 相同才是同一受检版本；不同版本是 `MergeCandidate`（需要组合）或 `stale`，不是“同一条 claim”。
  - 版本漂移（PR head 变、base 前进、deployment revision 变、branch 被 push、workspace dirty 变）→ 旧 claim/关系/验收置 `stale` 并设 `valid_until`；重读后才可恢复。禁止静默更新 binding。
  - PR 必须同时绑定 head 与 base；force-push 即 stale。部署必须绑定目标环境与 revision；账号必须绑定 provider id 与当前凭据身份；artifact 必须绑定 digest；本地仓库必须绑定 workspace fingerprint。
  - portfolio 的 claim 是准入约束，不是执行侧锁。需要强互斥的外部操作（部署、destroy、改账号）由执行侧持有真实锁/lease；portfolio 只记录声明与版本，不提供 force-unlock 入口。
  - 读取外部对象后到派发前的 TOCTOU 窗口：调度器在派发前重新读取版本；变化则取消派发并 `Superseded`，不做乐观继续。
- **理由**：没有版本的“同一对象”会把旧验收复用到新内容；SLSA 的 subject digest 与 open-swe 的 head/base 绑定都说明版本必须进入证据。
- **依据**：[29][9][37][38][16][27]
- **反面证据与应对**：外部对象可能没有稳定 etag/updated_at；应对：provider 不提供时用内容 digest 或 commit，仍不可得则 `Unknown`，不假设未变。读取与派发之间仍可能漂移；应对：派发前重读 + 失败即取消，接受少量重试。路径/remote 规范化可能把 fork 当 upstream；应对：provider repo id 优先，fork 关系显式声明，不自动等同。
- **被否决的备选**：只存对象 id 不存版本；用 mtime 当版本；用路径字符串当仓库身份；把 portfolio claim 当分布式锁并支持强制解锁。

### D10. 用户 portfolio 操作：pin/deadline 是覆盖层，archive 是账本命令，均不绕过 W1/W6

- **决策**：
  - `Pin`：per-principal 有序列表，存 `kiana.portfolio_user_state`；只有已 pin 的项能重排，重排上限可配；pin 只作为调度器的用户意图输入（调度器 D2 允许用户 pin 进入高带），不绕过 claim、不绕过依赖、不改变 Work 状态。unpin 幂等。
  - `Deadline`：per-principal 的 `due_at` 建议值；调度器决定是否采纳；过期不自动取消、不自动降级、不自动计失败。
  - `Archive/Unarchive`：走 work-ledger 命令；要求无活跃 Run、无未完成的 merge/split 作为源/父；归档保留全部记录与证据，可恢复；不删除（W6）。归档同时释放该 Work 的 active claim（state=`Released`），保留历史关系。
  - `DisplayGroup / SavedFilter`：覆盖层，允许悬空 `work_uid` 并显示“缺失/无权限”，不级联删除 Work。
  - 所有操作校验 principal 对 Work 的权限；`work_uid` 不是 capability；跨 owner pin 只允许只读引用且不影响对方调度。
- **理由**：pin 若变成 Work 的优先级字段，就会与调度器形成两套优先级；deadline 若自动取消会绕过取消语义；archive 若删除会违反 W6；覆盖层与账本分离能同时满足“用户视图”和“单一事实源”。
- **依据**：[11][21][50][1][7]
- **反面证据与应对**：低优先级 Work 被 pin 后持锁会引发优先级反转；应对：调度器在共享资源上用 ceiling/继承，portfolio 只提供成员集合。用户可能把 pin 当焦点；应对：UI 明确区分“置顶”和“切换当前 Work”，焦点仍由 `/work use` 控制。deadline 被误当 SLA 自动杀任务；应对：文档与命令拒绝自动取消。
- **被否决的备选**：pin = 高优先级字段；deadline = 自动取消；archive = 删除；把用户覆盖层写进 WorkHeader；允许跨 owner 直接改对方 Work 状态。

### D11. 读模型按 work_uid 聚合，带 watermark/incomplete；分组不是授权；租户分区

- **决策**：
  - `PortfolioSnapshot` 按 `work_uid` 聚合；Work 节点只保留展示所需的最小字段（state、owner、tip run、acceptance subject、reference/detached、时间），每个字段带 `source` watermark；不复制 objective/evidence 全文。
  - 快照带 `watermarks: BTreeMap<LedgerKey, u64>`、`computed_at_ms`、`incomplete: Vec<ReadGap>`；`as_of_seq()` 是 watermark 的摘要，不能伪造单一全局序号。任何 scope 不可读、扫描期间 watermark 前进、claim 未完成 → `incomplete`，相关冲突查询返回 `Unknown`。
  - 分组键：repo、外部对象、关系连通分量、阶段、owner、用户自定义组。分组是派生视图，不是授权，也不写入 Work；一个 Work 可属于多个组；悬空组显示为 `dangling`，不删除成员。
  - 租户/principal：账本扫描只覆盖调用者被授权的 tenant/workspace；claim 只暴露 `(key, mode, work_uid, domain, version)` 最小元数据，不暴露 objective/证据；不同租户不互扫，禁止全局查询后在内存过滤。
  - 现有 `WorkGraph`/`WorkGraphSet` 保持“会话结构视图”语义，不复用为 portfolio：其节点没有 `work_uid`、按 `parentSessionId` 分组、空图取不到、`skipped_sessions` 只计数；portfolio 必须单独按 `work_uid` 聚合，并把不可读会话显示为 `incomplete`。
  - 读模型可全量重建；增量更新与全量重建在同一 watermark 上必须字节一致（kiana-json）。
- **理由**：现有图投影无法跨会话识别同一 Work；`skipped_sessions` 只计数会把“读不到”误显示为“没有 Work”；分组若成为授权会造成越权；watermark 是防止混合版本判定的唯一可靠办法。
- **依据**：[36][52][10][28][2][3]
- **反面证据与应对**：扫描所有账本成本高；应对：按 tenant/workspace 缓存、增量更新、准入只读索引；缓存失效时回退全量重建。claim 最小暴露仍可能泄露 Work 存在性；应对：只在同 tenant/workspace 的冲突域暴露，跨域不显示计数。`WorkGraphSet` 的空图语义可能让 UI 误判；应对：portfolio 不复用它，且新增“未读会话”列表。
- **被否决的备选**：复用 `WorkGraphSet` 做 portfolio；用 `parentSessionId` 当 Work 身份；把 `skipped_sessions` 当 0；用 group 做权限；全局扫描后内存过滤；在快照里存 objective 全文。

### D12. 与调度器的唯一优先级权威：portfolio 只输出约束集，不输出顺序/阻塞/优先级

- **决策**：
  - portfolio 的输出固定为 `ConflictConstraintSet { watermarks, exclusions: Vec<ExclusionGroup>, dependencies: Vec<DependencyEdge>, merge_candidates, incomplete }`；不包含 `priority`、`rank`、`eta`、`victim`、`blocked`、`pause`。
  - 调度器在准入时读取约束集，计算候选优先级与等待队列；共享资源上的高优先级等待者由调度器对持锁者做优先级继承或资源 ceiling；victim 选择、抢占、公平全归调度器。
  - 调度器若无法获得一致 watermark 或约束集 `incomplete`，按 `Unknown` 处理（默认串行/等待），不得假定无冲突。
  - 调度器把 `constraints_watermarks` 与准入决定一起记录，便于解释与审计；portfolio 不保存调度决定。
  - 契约测试：`ConflictConstraintSet` 的序列化 schema 不得出现优先级/阻塞字段；若未来需要新字段，必须走版本化并证明不形成第二套判定。
- **理由**：Argo 的教训是“锁只声明互斥，排队在锁实现里”；若 portfolio 也排序，就会有两个优先级系统。优先级反转与 phantom deadlock 说明共享资源等待必须由同一个调度权威处理。
- **依据**：[7][22][50][9][32]
- **反面证据与应对**：调度器可能不实现资源 ceiling；应对：契约测试与评测场景（高优先级 Work 等低优先级持锁者）强制覆盖；未实现时 portfolio 输出 `Unknown`，让调度器等待而不是错误抢占。调度器读取约束集有延迟；应对：快照 watermark 校验，过期即重读。
- **被否决的备选**：portfolio 计算 `effective_priority`；portfolio 存 `blocked=true`；portfolio 维护等待队列；调度器直接读写 portfolio 内部存储（只允许 typed API）；把互斥组当成就绪队列。

### D13. 去重决策权：确定性证据 + 用户/PM 确认；只有幂等字段可自动合并

- **决策**：
  - portfolio 对每个候选给出三类建议，而不是直接动作：
    - `reference_only`：只读引用（claim `IS`）；适合“B 只需读 A 的产物”。
    - `queue`：硬冲突时由调度器串行；portfolio 不合并、不归档。
    - `merge`：需要单一组合交付时创建新 Work；必须组合验收。
  - 判定规则：
    - 同一物理外部对象（同分支/同 PR/同部署/同账号/同 worktree）且双方都要写 → 硬冲突；只能 queue 或 merge（merge 需要成员 owner 同意）。
    - 同一 repo 不同分支/worktree 写同一路径 → `merge_candidate`；可并行，但两者要落地必须组合验收；不做自动合并。
    - objective 相似/相同但没有共享资源声明 → 只给 `duplicates` 提示；不自动合并、不自动归档；默认保留独立 Work（协调成本可能高于收益）。
    - 一方只读、一方写 → 读方默认 `reference_only`（`IS`）；若读方需要冻结快照，则 `S` 并可能排队。
  - 权限：merge/split/archive 需要成员 owner 同意或策略审批；审批绑定 `request_key + 成员版本 + watermark`，任一漂移即失效，需重新审批。跨 owner 的同意记录在成员自己的账本，合并器不代写。
  - 自动合并只允许可交换/幂等字段：证据集合求并、标签、lineage 指针、已消耗预算求和（只读汇总）；objective、constraints、acceptance、生命周期、验收结论不可自动合并。
  - 不可逆外部副作用（已 push、已部署、已发消息）未完成补偿前，不允许 archive/merge 覆盖；只能 queue/reference 或先执行补偿 Run。
  - PM/Worker 自报“无重复/已合并”只作候选；确定性键命中或组合验收通过才是门禁。LLM 相似度只用于排序候选，且必须双向顺序一致或人工确认。
- **理由**：Jira/GitHub issue 的声明与状态分离说明“关系”不应自动推进；Sentry 的 unmerge 说明合并必须可逆；self-correction 与 MAST 说明提出者不能自证；LLM-as-judge 偏差说明相似度不能作权威。
- **依据**：[19][23][25][42][44][41][24][1]
- **反面证据与应对**：用户确认可能疲劳，导致默认点“同意”；应对：默认拒绝自动合并、提供排序候选与证据摘要、对高风险操作要求二次确认。确定性证据可能误报（同一路径不同语义）；应对：merge_candidate 不自动合并，组合验收兜底。无共享资源的相同 objective 可能确实重复；应对：只提示、不自动处理；评测统计用户实际选择。
- **被否决的备选**：LLM 自动 merge；相似度自动归档；冲突即 merge；冲突即取消一方；把 `duplicates` 关系当作自动合并命令；由提出合并的 PM 自己验收。

### D14. 持久化与迁移：账本 v3 承载声明与 lineage，用户覆盖层独立，全部走 kiana-json

- **决策**：
  - `kiana.work_records` 升到 **v3**：`WorkHeader` 新增 `relations: Vec<WorkRelation>`、`claims: Vec<ResourceClaim>`、`merged_from: Vec<WorkUid>`、`split_from: Option<WorkUid>`、`portfolio_seq: u64`；顶层保留 `version/nextWorkId`，新增 `portfolioSeq`。关系/claim 与 Work 同文件、同事务，保证声明与 Work 版本原子。
  - v2 → v3 为加字段迁移：加载 v2 时补空数组/0；首次写 v3 前做 one-time 备份（沿用 WP05-S1 的备份模式）；旧二进制不能读 v3，回滚 = 恢复备份，文档明确写出，不做“旧版忽略新字段”的假设。
  - 用户覆盖层独立为 `kiana.portfolio_user_state` v1：`{version, principals: { principal: { pins, deadlines, groups, filters } }}`；只引用 `work_uid`，不存 Work 状态；文件按 principal 分区写入，全部走 kiana-json。
  - 所有写入磁盘、发给模型、进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`sort_js_keys`、`format_js_number`）；关系/claim/快照测试必须验证字节稳定与键序稳定。
  - ID 与幂等：`RelationId`/`ClaimId` 用 UUID v4；`request_key` 建唯一索引，同 key 不同 payload 返回 `RequestKeyConflict`；同一 `(kind, from, to)` 的有效关系唯一，重复声明返回已有记录。
  - 历史关系保留 `valid_until` 与 `state=historical`；GC 只能清理已导出/已审计且非 active、非 merge/split lineage 的记录；禁止静默删除可恢复 Work（W6）。
  - 快照 schema 与事件 schema 版本化：`portfolio.snapshot.v1`、`portfolio.event.v1`；未知版本 fail-closed，不猜测字段。
- **理由**：关系/claim 必须与 Work 版本原子，否则崩溃会造成“有 Work 无声明/有声明无 Work”；独立覆盖层避免用户偏好污染 Work 事实；kiana-json 是硬约束，字节稳定关系到持久化与测试。
- **依据**：[1][2][3][5][36][52]
- **反面证据与应对**：v3 迁移有风险；应对：备份、版本拒绝、迁移测试与回滚演练；v3 增大单文件写入量；应对：关系/claim 按 Work 分区，索引在内存构建，定期压缩历史；UUID 非确定性使快照字节依赖插入顺序；应对：序列化前按 `(kind, from, to, valid_from, id)` 排序，或用 BTreeMap 键控。
- **被否决的备选**：用 `serde_json` 直接序列化；把关系写进每个会话的独立文件（跨 owner 双写）；无版本 schema；内存-only；用 `work_id` 作为跨 Work 键。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// 所有持久化/协议结构都实现 kiana_json 的稳定编码；这里省略 derive。
pub type LedgerSeq = u64;
pub type TenantId = String;
pub type WorkspaceId = String;
pub type ConversationId = String;
pub type WorkUid = String;   // 跨会话稳定；work_id 只用于会话内展示
pub type RunId = String;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Scope {
    pub tenant: TenantId,
    pub workspace: WorkspaceId,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ObjectKind {
    Repo,
    Worktree,
    Branch,
    Path,
    PullRequest,
    Deployment,
    Account,
    Artifact,
    DbRow,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectKey {
    pub scope: Scope,
    pub provider: String,       // github / gitlab / local / aws / ...
    pub kind: ObjectKind,
    pub canonical: String,      // 规范化后的键；raw 另存展示
}

#[derive(Clone, Debug)]
pub enum VersionBinding {
    Commit { sha: String },
    BranchTip { sha: String, base: String },
    PullRequest { head_sha: String, base_sha: String, provider_updated_at: Option<String> },
    Deployment { revision: String, etag: Option<String> },
    Account { updated_at: Option<String>, credential_id: Option<String> },
    Artifact { digest: String },
    WorkspaceFingerprint {
        commit: Option<String>,
        dirty_hash: String,
        untracked_hash: String,
        config_hash: String,
        env_hash: String,
    },
    Unknown { raw: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LockMode { NL, IS, IX, S, SIX, X }

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaimIntent { Read, WriteFile, WriteAll, Commit, Push, Integrate, Deploy, Delete }

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutionDomain {
    Workspace { workspace: WorkspaceId, worktree: Option<String> },
    Branch { repo: ObjectKey, branch: String },
    External { object: ObjectKey },
    None,
}

#[derive(Clone, Debug)]
pub struct ResourceClaim {
    pub id: String,
    pub key: ObjectKey,
    pub mode: LockMode,
    pub intent: ClaimIntent,
    pub holder: ClaimHolder,
    pub domain: ExecutionDomain,
    pub version: Option<VersionBinding>,
    pub state: ClaimState,
    pub lease_until_ms: Option<u64>,
    pub declared_at: LedgerSeq,
}

#[derive(Clone, Debug)]
pub struct ClaimHolder {
    pub work_uid: WorkUid,
    pub run_id: Option<RunId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaimState { Active, Released, Expired, Superseded, Unresolved }

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum RelationKind {
    Blocks,          // inverse: BlockedBy
    Duplicates,      // inverse: DuplicatedBy；对称提示，不自动合并
    Clones,          // inverse: ClonedBy
    RelatesTo,       // symmetric
    SharesResource,  // symmetric
    MergedInto,      // inverse: MergedFrom
    SplitFrom,       // inverse: SplitInto
    SucceededBy,     // inverse: SucceededFrom
    LifecycleDependent, // 显式级联，默认不用
}

impl RelationKind {
    pub fn inverse(&self) -> Self { /* 一一映射；RelatesTo/SharesResource 返回自身 */ }
    pub fn is_symmetric(&self) -> bool { matches!(self, Self::RelatesTo | Self::SharesResource) }
}

#[derive(Clone, Debug)]
pub enum RelationSource {
    Declared { by: ConversationId, at: LedgerSeq },
    Observed { run_id: RunId, evidence: EvidenceRef },
    Derived { rule: String, inputs: Vec<String> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RelationState { Proposed, Confirmed, Refuted, Stale, Historical }

#[derive(Clone, Debug)]
pub struct WorkRelation {
    pub id: String,
    pub kind: RelationKind,
    pub from: WorkUid,
    pub to: WorkUid,
    pub source: RelationSource,
    pub state: RelationState,
    pub binding: Option<VersionBinding>,
    pub valid_from: LedgerSeq,
    pub valid_until: Option<LedgerSeq>,
    pub note: Option<String>,
    pub evidence: Vec<EvidenceRef>,
}

#[derive(Clone, Debug)]
pub struct EvidenceRef {
    pub work_uid: WorkUid,
    pub run_id: Option<RunId>,
    pub locator: String,       // path@commit、对象@version、tool_call_id
    pub digest: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DependencyBinding {
    pub id: String,
    pub dependent: WorkUid,
    pub upstream: WorkUid,
    pub required: RequiredOutcome,
    pub on_missing: MissingPolicy,
    pub binding: VersionBinding,
    pub created_from: String,  // WorkRelation id
}

#[derive(Clone, Debug)]
pub enum RequiredOutcome {
    AcceptedSubject { selector: String }, // 上游 acceptance subject digest / artifact selector
    Artifact { digest: String },
    AnyAccepted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MissingPolicy { Wait, NeedsReplan, Blocked }

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DependencyEligibility {
    Satisfied { upstream: WorkUid, subject: Option<String> },
    Pending { upstream: WorkUid, reason: String },
    Invalidated { upstream: WorkUid, expected: String, current: Option<String> },
    Blocked { upstream: WorkUid, reason: String }, // 例如 CompensationPending
    Unknown { missing: Vec<String> },
}

#[derive(Clone, Debug)]
pub enum OverlapVerdict {
    Compatible,
    Conflict { witnesses: Vec<ClaimWitness> },
    MergeCandidate { reason: MergeReason, members: Vec<WorkUid> },
    Unknown { missing: Vec<String> },
}

#[derive(Clone, Debug)]
pub struct ClaimWitness {
    pub left: String,   // claim id
    pub right: String,
    pub key: ObjectKey,
    pub left_mode: LockMode,
    pub right_mode: LockMode,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergeReason {
    ConcurrentSourceEdits,     // 不同分支/worktree 写同一路径
    DifferentVersionsSameObject,
    DeclaredDuplicates,
    SharedArtifactAncestor,
}

#[derive(Clone, Debug)]
pub struct WorkPortfolioNode {
    pub work_uid: WorkUid,
    pub work_id_display: String,
    pub owner: ConversationId,
    pub state: String,                 // 只投影，不解释状态机
    pub acceptance_subject: Option<String>,
    pub reference_only: bool,
    pub detached: bool,
    pub tip_run: Option<RunId>,
    pub claims: Vec<String>,           // claim id
    pub relations: Vec<String>,        // relation id
    pub source_seq: LedgerSeq,
}

#[derive(Clone, Debug)]
pub struct PortfolioSnapshot {
    pub schema_version: u16,           // 1
    pub scope: Scope,
    pub watermarks: std::collections::BTreeMap<String, LedgerSeq>,
    pub computed_at_ms: u64,
    pub works: std::collections::BTreeMap<WorkUid, WorkPortfolioNode>,
    pub relations: std::collections::BTreeMap<String, WorkRelation>,
    pub claims: std::collections::BTreeMap<String, ResourceClaim>,
    pub dependencies: std::collections::BTreeMap<String, DependencyBinding>,
    pub incomplete: Vec<ReadGap>,
}

#[derive(Clone, Debug)]
pub struct ReadGap {
    pub scope: Scope,
    pub ledger: Option<String>,
    pub reason: String,                // unreadable / permission / corrupt / stale
}

#[derive(Clone, Debug)]
pub struct ConflictConstraintSet {
    pub schema_version: u16,           // 1
    pub watermarks: std::collections::BTreeMap<String, LedgerSeq>,
    pub exclusions: Vec<ExclusionGroup>,
    pub dependencies: Vec<DependencyEdge>,
    pub merge_candidates: Vec<MergeCandidateView>,
    pub incomplete: Vec<ReadGap>,
    // 故意没有：priority / rank / eta / victim / blocked / pause
}

#[derive(Clone, Debug)]
pub struct ExclusionGroup {
    pub resource: ObjectKey,
    pub mode: LockMode,
    pub members: Vec<ClaimHolder>,
    pub unknown: bool,
}

#[derive(Clone, Debug)]
pub struct DependencyEdge {
    pub binding_id: String,
    pub dependent: WorkUid,
    pub upstream: WorkUid,
    pub eligibility: DependencyEligibility,
}

#[derive(Clone, Debug)]
pub struct MergeCandidateView {
    pub members: Vec<WorkUid>,
    pub reason: MergeReason,
    pub resources: Vec<ObjectKey>,
    pub required_acceptance: String,   // composed candidate spec id
}

#[derive(Clone, Debug)]
pub struct Lineage {
    pub merged_from: Vec<WorkUid>,
    pub split_from: Option<WorkUid>,
    pub forked_from: Option<WorkUid>,
    pub succeeded_by: Option<WorkUid>,
}

#[derive(Clone, Debug)]
pub struct MergeRequest {
    pub request_key: String,
    pub members: Vec<WorkUid>,
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: Vec<String>,
    pub merge_order: Vec<WorkUid>,
    pub base_versions: std::collections::BTreeMap<WorkUid, VersionBinding>,
    pub approvals: Vec<Approval>,
}

#[derive(Clone, Debug)]
pub struct MergePlan {
    pub request_key: String,
    pub new_work_uid: Option<WorkUid>,
    pub merged_from: Vec<WorkUid>,
    pub referenced_runs: Vec<MergedRunRef>,
    pub combined_acceptance: String,
    pub budget_policy: BudgetPolicy,
}

#[derive(Clone, Debug)]
pub struct MergedRunRef {
    pub source_work_uid: WorkUid,
    pub run_id: RunId,
    pub role: String,
}

#[derive(Clone, Debug)]
pub struct SplitRequest {
    pub request_key: String,
    pub parent: WorkUid,
    pub children: Vec<ChildSpec>,
    pub inheritance: InheritanceSnapshot,
    pub expected_parent_version: VersionBinding,
}

#[derive(Clone, Debug)]
pub struct ChildSpec {
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: Vec<String>,
    pub write_scopes: Vec<ObjectKey>,
}

#[derive(Clone, Debug)]
pub struct InheritanceSnapshot {
    pub parent_version: VersionBinding,
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: Vec<String>,
    pub confirmed_facts: Vec<EvidenceRef>,
    pub decisions: Vec<String>,
    pub open_questions: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum BudgetPolicy {
    NewAllocation { amount: u64 },
    ExplicitTransfer { from: WorkUid, amount: u64 },
    PreserveSourceConsumed,
}

#[derive(Clone, Debug)]
pub struct Approval {
    pub principal: ConversationId,
    pub member: WorkUid,
    pub request_key: String,
    pub bound_versions: std::collections::BTreeMap<WorkUid, VersionBinding>,
    pub approved_at: LedgerSeq,
}

pub enum PortfolioError {
    UnknownWork(WorkUid),
    StaleSnapshot { expected: String, actual: String },
    IncompleteScope { scope: Scope, reason: String },
    Conflict { witnesses: Vec<ClaimWitness> },
    UnparsableObject { raw: String, kind: ObjectKind },
    DuplicateClaim { key: ObjectKey, holder: ClaimHolder },
    RequestKeyConflict { request_key: String },
    DependencyCycle { path: Vec<WorkUid> },
    MergeRejected { reasons: Vec<String> },
    SplitRejected { reasons: Vec<String> },
    NotAuthorized { principal: ConversationId, work_uid: WorkUid },
    SchemaUnsupported { found: u32, supported: u32 },
    Cancelled,
}

pub struct PortfolioView {
    snapshot: PortfolioSnapshot,
}

impl PortfolioView {
    pub fn snapshot(&self) -> &PortfolioSnapshot;
    pub fn as_of(&self) -> &std::collections::BTreeMap<String, LedgerSeq>;
    pub fn work(&self, uid: &WorkUid) -> Option<&WorkPortfolioNode>;
    pub fn relations_of(&self, uid: &WorkUid) -> Vec<&WorkRelation>;
    pub fn check_claims(&self, candidate: &[ResourceClaim]) -> OverlapVerdict;
    pub fn constraints_for(&self, works: &[WorkUid]) -> ConflictConstraintSet;
    pub fn dependency_eligibility(&self, dep: &DependencyBinding) -> DependencyEligibility;
    pub fn can_admit(&self, uid: &WorkUid, at: &std::collections::BTreeMap<String, LedgerSeq>) -> Result<(), PortfolioError>;
}

// 写入面：只通过 Work 自己的账本命令；不提供跨 Work 直写。
pub enum PortfolioCommand {
    DeclareRelation { request_key: String, relation: WorkRelation },
    RetractRelation { request_key: String, relation_id: String, reason: String },
    DeclareClaim { request_key: String, claim: ResourceClaim },
    ReleaseClaim { request_key: String, claim_id: String },
    TransferClaim { request_key: String, claim_id: String, to: ClaimHolder },
    SetPin { request_key: String, work_uid: WorkUid, pinned: bool, order: Option<u32> },
    SetDeadline { request_key: String, work_uid: WorkUid, due_at_ms: Option<u64> },
    ArchiveWork { request_key: String, work_uid: WorkUid, reason: String },
    UnarchiveWork { request_key: String, work_uid: WorkUid },
    RequestMerge { request_key: String, request: MergeRequest },
    RequestSplit { request_key: String, request: SplitRequest },
}
```

## 与其他模块的接口

| 模块 | portfolio 提供 | portfolio 消费 | 禁止 |
|---|---|---|---|
| work-ledger | 关系/claim/lineage 的 schema 与合法性检查；`MergePlan`/`SplitPlan` 建议 | `WorkHeader`、Run、验收状态、journal、owner 授权 | 直接写别的 Work 状态；绕过 W1/W2/W5/W6 |
| work-scheduler | `ConflictConstraintSet`（互斥组、依赖 eligibility、merge_candidate、incomplete） | 准入结果、调度是否采纳、执行的 claim 释放 | 优先级/排队/victim/blocked；portfolio 不派发 |
| plan-task-graph | 跨 Work 的 claim/关系视图 | Work 内 `write_set`、`observed_writes/read`、接口冻结信息 | 反向修改计划 DAG；把单 Work 边当跨 Work 依赖 |
| context-compiler | `PortfolioSnippet`（≤8 个相关 Work 的指针 + 状态 + 冲突提示，带 watermark） | 当前 Work、焦点、请求上下文 | 注入旧 Work 的原文/证据全文；绕过版本有效性 |
| conversation-focus | 相关 Work 的只读提示 | 当前焦点/`/work use` 状态 | 改变焦点、切换当前 Work |
| acceptance-gate | 合并成员、版本、顺序、`ComposedCandidate` 输入；拆分后的独立验收目标 | 组合验收结论、Superseded、subject digest | 自己判定 accepted；复制成员验收 |
| receipt-evidence | 证据指针与 lineage 复制 | 不可变 `EvidenceRef`、locator、digest | 摘要替代原始凭证；复制内容 |
| human-attention | merge/split/archive 审批请求与版本绑定 | 用户确认/拒绝、审批有效期 | 自动批准；无版本绑定的批准 |
| budget-governor | 合并/拆分的预算策略与归属 | 预算分配/转移结果、消耗 | 隐式合并预算；重复计费 |
| trust-boundary / permissions | claim 的授权元数据、租户分区 | 调用者身份、tenant/workspace、owner 关系 | `work_uid` 当 capability；跨租户扫描 |
| eval | 去重/冲突/合并的可观测指标与 fixtures | 三臂评测结果、subset shift 分析 | 以 token 节省替代独立验收率 |

补充：

- **work-ledger**：v3 的 `relations/claims/merged_from/split_from/portfolio_seq` 由 ledger 持久化；portfolio 只通过 `PortfolioCommand` 发起，ledger 负责单写者、版本与备份。archive 命令必须在 ledger 内完成“无活跃 Run”检查与 claim 释放。
- **work-scheduler**：调度器只依赖 `kiana-portfolio` 的纯类型（新 crate），不依赖 `kiana-session`；portfolio 快照由 session 侧构建后传入。调度器把 `watermarks` 与准入决定一起持久化，迟到结果只入历史。
- **context-compiler**：`PortfolioSnippet` 只在 PM 明确需要“有哪些相关 Work/是否冲突”时注入；默认不注入。片段中旧/`stale` 关系必须排除或标 `historical`，不能把旧证据当当前事实。
- **acceptance-gate**：合并 Work 的验收只能走 `ComposedCandidate`；拆分后的每个子 Work 独立验收，父 Work 的旧验收保留为历史。组合树失败时整批 `Superseded`，portfolio 不得把部分成员标成已合并。
- **conversation-focus**：pin 不是焦点，焦点仍由 `kiana.work.focus` 与 `/work use` 控制；portfolio 不写 `work_context.rs` 的 checkpoint，只在需要时追加只读片段。

## Kiana 现状差距与落地切入点

### 现状（已核对的代码与规格）

| 现状 | 证据 | 对 portfolio 的影响 |
|---|---|---|
| Work 身份有 `work_uid`，但图节点只有会话内 `work_id` | `work_store.rs:980-1026`；`work_graph.rs:55-80` | 跨会话无法从图恢复同一 Work；portfolio 必须按 `work_uid` 聚合 |
| `WorkGraphSet` 按 `parentSessionId` 分组，空图取不到，`skipped_sessions` 只计数 | `work_graph.rs:334-358`；`work_store.rs:1635,1685` | 同 repo 跨会话不可见；读不到会话会被误判为“没有 Work”；不能复用为 portfolio |
| 只有 `forked_from`、`legacy_resumed_from`、`reference_only`、`detached` 占位 | `work_store.rs:980-1026` | 没有关系、依赖、claim、merge/split 类型 |
| `fork_work` 只做新 uid 的 fork_copy；`fork_reference/import` 未实现 | `work_store.rs:1746`；`WORK-DOMAIN-MODEL.md:147,211-212` | 跨 owner 只读引用、导入尚无落地；合并/拆分需要新命令 |
| 验收只有单 Work 维度，组合候选只在设计文档 | `16-acceptance-gate.md:370-401` | 合并 Work 今天无法获得组合验收；必须先有 `ComposedCandidate` |
| `work_context.rs` 只投影当前 Work 与焦点，`<work-context>` 无相关 Work/冲突 | `work_context.rs:370,813,846,896` | PM 看不到 portfolio；需要可选片段，不能改变焦点 |
| 没有跨 Work 的 observed read/write 汇总 | `06-plan-task-graph.md:240,446,687,812` 仅为设计 | 声明不完备时缺少兜底；需要 runtime 记录并汇总 |
| 没有 `kiana-scheduler`，`activeRunId` 唯一，跨 Work 串行 | `work_store.rs:980-1026`；`10-work-scheduler.md:1339` | 约束集暂时无法被调度器消费；先做记录/展示，调度落地后再强制 |
| 账本 v2 无关系/claim/lineage 字段 | `work_store.rs:35-44,766-821` | 需要 v3 迁移、备份与回滚演练 |
| 所有 JSON 已要求 kiana-json | `CLAUDE.md` 硬约束 #3；`work_graph.rs` 的 `stringify` | 关系/快照必须同样编码；测试要字节稳定 |
| 用户只有 `/work use` 焦点，没有 pin/deadline/archive/merge/split 命令 | `work_context.rs`；`work_api.rs` | 需要新增命令与授权检查 |

### 差距编号

- **G1 身份**：`WorkGraphNode` 无 `work_uid`，`WorkGraph` JSON 用十进制 `workId`；跨会话/跨 owner 无法定位同一 Work。
- **G2 分组**：`WorkGraphSet` 按父会话分组，空图返回 `None`，`skipped_sessions` 仅计数；不能表达“同一 repo 的多个会话”。
- **G3 关系**：除 `resumedFrom`/`forkedFrom` 外没有任何跨 Work 关系；无 blocks/duplicates/merge/split 类型。
- **G4 资源声明**：没有外部对象键、锁模式、claim、版本绑定；无法发现同一 PR/部署/账号被两个 Work 认领。
- **G5 观测写集**：设计中有 `observed_writes`，但未形成跨 Work 的运行时汇总；声明缺失时无兜底。
- **G6 合并/拆分**：`fork_work` 只有 fork_copy；没有 `merged_from`/`split_from`；W5 禁止 Run 迁移（这是约束，不是缺口）。
- **G7 引用/导入**：`reference_only/detached` 是占位；`fork_reference/import` 未实现；跨 owner 只读引用没有接收方校验。
- **G8 组合验收**：`ComposedCandidate` 只在 `16-acceptance-gate.md`；合并 Work 无法被当前 gate 验收。
- **G9 上下文**：`<work-context>` 只给单 Work 状态；PM 看不到相关 Work、冲突、依赖。
- **G10 读模型/隔离**：没有 `PortfolioSnapshot`、watermark、incomplete、租户分区；`list_all_sessions` 是内部 API。
- **G11 调度接口**：没有 `ConflictConstraintSet` 消费方；当前串行，无法验证真实调度下的互斥/依赖。
- **G12 持久化/迁移**：账本 v2 无字段；没有用户覆盖层；没有 v3 迁移/备份/回滚。
- **G13 用户操作**：没有 pin/deadline/archive/merge/split 命令与审批。
- **G14 测试**：没有重复/冲突/合并/拆分的确定性 fixtures，也没有守恒测试。

### 落地切入点（按阶段）

**P0：新纯 crate `crates/kiana-portfolio/`**

- 只放类型与算法：`ObjectKey` 规范化、`RelationKind` 词表/反向、锁模式兼容矩阵、`OverlapVerdict` 计算、依赖 eligibility、环检测、`PortfolioSnapshot`/`ConflictConstraintSet`、`kiana-json` 编码。
- 依赖只有 `kiana-json`（可加 `thiserror`/`uuid` 若 workspace 已有精确 pin；不新增版本升级），不依赖 `kiana-session`、`kiana-coding-agent`，避免循环。
- 全部算法无 I/O，可用表驱动测试穷举；这是“先证明判定正确，再接执行”的最小切口。

**P1：账本 v3 + 声明与读模型**

- `crates/kiana-session/src/subagent/work_store.rs`：v3 顶层 `portfolioSeq`；`WorkHeader` 加 `relations/claims/merged_from/split_from/portfolio_seq`；v2→v3 迁移与一次性备份；复用现有 durable store 的单写者。
- `crates/kiana-session/src/subagent/portfolio_bridge.rs`（新）：构建 `PortfolioSnapshot`，聚合可读账本，维护 `incomplete`，执行 `PortfolioCommand` 的授权/幂等检查。
- `crates/kiana-session/src/agent_session/work_api.rs`：`/work relate|unrelate|claim|release|pin|unpin|deadline|archive|unarchive`。
- `crates/kiana-config/src/settings/portfolio.rs`（新）：`enabled`、`enforce_admission`（默认 false，直到调度器落地）、`unknown_policy = serialize`、`merge_requires_approval = true`、`max_relations_per_work`、`max_split_children`、`max_split_depth`。
- 暂不改变 `work_context.rs` 的焦点语义；只在 `/portfolio status` 展示。

**P2：准入约束与观测写集**

- `crates/kiana-session/src/subagent/portfolio_bridge.rs` 从 `DurableWorkStore` + 运行时 Run 记录汇总 `observed_writes`；越界写发 `ClaimEscalated`。
- `crates/kiana-scheduler/`（按 `10-work-scheduler.md` 的新 crate）依赖 `kiana-portfolio` 类型，在准入时消费 `ConflictConstraintSet`；调度器实现优先级与 ceiling。
- `crates/kiana-session/src/work_context.rs` 增加可选 `<work-portfolio>` 片段（≤8 项，只放指针/状态/冲突，不注入证据正文）；不改变 `kiana.work.focus`。
- `/portfolio status|conflicts|explain`；`enforce_admission` 打开后，`Unknown` 默认串行。

**P3：合并/拆分与组合验收**

- 依赖 `kiana-acceptance`（`16-acceptance-gate.md` 的新 crate）实现 `ComposedCandidate`；`portfolio_bridge` 生成 `MergePlan`/`SplitPlan`，ledger 原子创建新 Work + lineage。
- 合并 Work 走组合验收；拆分后的子 Work 独立验收；父 Work 归档。
- 守恒测试：Run/证据/预算/验收不重复、不丢失；unmerge/unsplit 可恢复。
- 审批接入 human-attention，绑定 `request_key + 版本 + watermark`。

**P4：评测与默认策略**

- 建立 portfolio-eval 语料与三臂/消融评测；根据结果调整 `unknown_policy`、是否允许 merge_candidate 并行、split 深度上限。
- 只有在评测证明独立验收率不降、重复派工/重复计费显著下降后，才把 `enforce_admission` 默认打开。

## 验证与评测

### 确定性测试（可证伪）

1. **锁矩阵穷举**（`kiana-portfolio/tests/claim_matrix.rs`）：对 6×6 模式对断言兼容表；`IS` vs `IX` 兼容、`S` vs `IX` 不兼容、`X` vs 任意非 NL 不兼容、`SIX` vs `X` 不兼容；对 `compatible(a,b) == compatible(b,a)` 做表驱动断言。
2. **对象键规范化**（`object_key.rs`）：同一 repo 的两个 worktree、`ssh`/`https` 同一 remote、带 `.git`/尾斜杠、大小写 host → 同一 `Repo` 键；symlink `.git` 或无效 gitdir → 拒绝/`Unknown`；fork 与 upstream 不因 remote 相似而误判为同一。
3. **冲突四态黄金表**（`conflict.rs`）：同一分支两写 → `Conflict`；不同分支同路径 → `MergeCandidate`；同一 PR 两写 → `Conflict`；同 repo 不同分支不同路径 → `Compatible`；未声明 → `Unknown`；无法解析 → `Unknown`；只读/写 → `Compatible`；只读需要冻结快照（S）→ `Conflict`。
4. **依赖 eligibility**（`dependency.rs`）：上游 accepted digest d1、下游绑定 d1；上游 replan 后仍 d1 → `Satisfied`；上游 d2 → `Invalidated`；上游 rejected → `Blocked{CompensationPending}`；补偿完成 → `Invalidated/Unsatisfied`；上游超预算 → `Pending{BudgetHeld}`。
5. **环检测**（`cycle.rs`）：自环、2 环、3 环在声明时返回 `DependencyCycle`；DAG 通过；快照不完整 → `Unknown` 且不产生暂停事件；旧快照的环在新 watermark 下消失 → 不自动取消、返回 `Compatible`。
6. **合并守恒**（`merge.rs`）：合并前后 Run 总数守恒（原 Work 的 Run 全部仍在原 Work）；新 Work 的 `merged_from` 与成员一致；证据条数守恒（指针集合大小不变）；成员 `accepted` 不变；合并 Work 只有组合验收后才 accepted；unmerge 后原 Work 状态与关系历史正确。
7. **拆分守恒**（`split.rs`）：父 Work 归档且无活跃 Run；子 Work 新 uid；父 Run 数不变；子 Work 写范围两两不相交；继承快照逐字段等于父版本；没有证据被内容复制；unsplit 条件不满足时拒绝。
8. **版本漂移**（`version.rs`）：PR head 变化 → claim 与验收 `stale`；base 前进 → 组合候选 `Superseded`；deployment revision 变化 → 旧 claim 不再 active；workspace dirty 变化 → fingerprint 不同，关系需重算。
9. **读模型一致性**（`snapshot.rs`）：同一 watermark 全量重建与增量更新产生相同字节（经 `kiana-json`）；`work_uid` 跨会话聚合正确；`skipped_sessions`/不可读 scope → `incomplete` 且 `check_claims` 返回 `Unknown`；空图不会被当成“无冲突”。
10. **租户/授权**（`authz.rs`）：跨 tenant 查询拒绝；claim 最小元数据不包含 objective/证据；`work_uid` 单独不能越权读；dangling pin 只显示不执行。
11. **幂等**（`idempotency.rs`）：同 `request_key` 同 payload 返回同一 relation/claim/merge 结果；不同 payload → `RequestKeyConflict`；重复 `DeclareClaim` 不重复计数；重复 `release` 幂等。
12. **调度契约**（`constraint_contract.rs`）：`ConflictConstraintSet` 序列化中不存在 `priority/rank/blocked/victim` 字段；高优先级等待低优先级持锁者的 fixture 只能由调度器 ceiling 逻辑解决；portfolio 不产生 dispatch/pause 调用。
13. **取消语义**（`cancel.rs`）：依赖/合并/拆分操作传入 `CancellationToken`；取消后返回 `Cancelled`，不留下半写状态；环检测用永不结束的上游 fixture 证明没有用 timeout 代替取消。
14. **迁移/回滚**（`migration.rs`）：v2 ledger 加载 → v3 补空字段；首次写 v3 生成备份；备份恢复后 v2 可读；v3 未知版本 fail-closed；`portfolio_user_state` 读写不触碰 Work 账本。
15. **字节稳定**（`json_stable.rs`）：关系/claim/快照的 `kiana-json` 输出键序、数字格式、转义稳定；同一输入多次序列化字节相同。

### 集成测试

- `kiana-session/tests/portfolio_flow.rs`：两个会话各创建一个 Work，声明同一 repo 不同分支同路径 → `MergeCandidate`；同一分支两写 → `Conflict`；一个 Work 声明依赖另一个的 accepted digest → eligibility 变化；归档释放 claim。
- `kiana-session/tests/merge_flow.rs`：创建两个 accepted Work → MergeRequest → 新 Work + merged_from + 组合验收 fixture；成员版本变化 → Superseded；unmerge 恢复。
- `kiana-session/tests/split_flow.rs`：父 Work 归档、两个子 Work 独立验收；子 Work 写范围相交 → 拒绝；unsplit 条件。
- `kiana-session/tests/work_context_portfolio.rs`：`<work-portfolio>` 只包含有效/当前关系，stale 不注入；焦点 marker 不变；长度上限生效。

### 评测（三臂 + portfolio 消融）

- **臂**：A 单 agent；B PM + 单 Worker；C PM + 按需并行（有 portfolio）；C′ PM + 按需并行（关闭 portfolio 判定，只保留声明展示）。同一 DeepSeek、同一 harness、同一预算与工具集；预注册。
- **主指标**：独立验收率（held-out acceptance gate，禁止自证）；误判完成率（被标 accepted 但独立 gate 拒绝的比例）。
- **去重/组合指标**：
  - 重复派工率 = 与另一个 Work 在同一对象/路径上发生观测写重叠的 Run 数 / 总 Run 数；
  - 重复计费率 = 重复/重叠 Run 消耗的 token / 总 token；
  - 硬冲突 precision = 被标 `Conflict` 且人工/回放确认为真的对数 / 全部 `Conflict` 对数（目标 ≥ 0.95）；
  - false-independent 率 = 人工标为冲突但被判 `Compatible` 的比例（同对象硬冲突目标为 0；路径级报告并设上限）；
  - merge_candidate recall = 被标 `MergeCandidate` 的真重叠 / 全部真重叠；
  - unknown 率 = `Unknown` 判定 / 全部判定（用于判断声明 UX 是否可用）。
- **合并/拆分指标**：守恒违规数必须为 0（Run/证据/预算/验收/uid 唯一性）；合并后组合验收通过率；unmerge/unsplit 成功率；合并后 subset shift（成功任务集合变化）必须报告。
- **成本**：wall-clock、总 token、协调开销（关系/claim 数量、等待时间）作为次要指标；不以 token 节省作为主指标（Beyond Token Savings / Complexity Trap 的教训）。
- **语料**：从真实 dogfooding 会话构造 portfolio-eval-v1：注入同一 bug 从 CLI/桌面重复提交、同一 PR 后续修复、不同分支同文件、A 被拒绝后 B 依赖、同部署环境；人工标注冲突对与正确处置（reference/queue/merge）。预注册后冻结，held-out 评测。
- **失败注入**：合并/拆分过程中杀进程、账本写入失败、watermark 前进、外部对象在派发前变化、claim 释放丢失；验证重建、幂等、无重复 Run/预算。
- **规模**：合成 10k Works / 100k claims 的准入查询与快照重建，报告 p50/p95 延迟与内存；目标由 SLO 预注册，不冒充实验证据。

### 判定与回退

- 若 **false-independent > 0**（同对象硬冲突被漏判）或 **守恒违规 > 0**：禁止打开 `enforce_admission`，退回 D3/D4 的保守串行。
- 若 **unknown 率 > 30%** 且重复派工率不降：说明声明 UX/对象规范化不可用，先修声明，不扩大自动判定。
- 若 **C 的独立验收率不高于 B** 或 **合并后 subset shift 显著变差**：默认关闭自动 merge/split，只保留关系展示与 reference_only。

## 未解决风险

1. **最大风险：false-independent 与 false merge**。资源声明天然不完备（agent 工具非 hermetic）；漏判会把两个 Work 当成独立，造成重复派工、双部署、双计费；误合并会掩盖失败。缓解：unknown 默认不放行、observed_writes 兜底、组合验收、独立 gate、评测门禁；仍无法证明完备。
2. **unknown 过度串行**：声明 UX 不成熟时，大多数判定是 unknown，系统退化为串行，portfolio 的收益被协调成本吃掉；需要实测 unknown 率与 false-block 率。
3. **Work 级合并的验收/预算没有先例**：没有论文或产品验证“合并两个已完成 Work、重做组合验收、保持预算守恒”的代价；重新验收可能比收益更贵。
4. **证据/预算迁移的理论缺口**：CRDT 只给可交换条件，Sagas 只给补偿语义，均未覆盖 agent Work 的预算归属、双重计数与验收重绑；本文用“新预算 + 显式转移 + 原消耗保留”是保守设计，不是已证最优。
5. **两套优先级/优先级反转**：portfolio 与调度器边界若执行不严，会出现第二套 blocked/priority；共享资源 ceiling/继承必须由调度器实现，契约测试只能覆盖已实现路径。
6. **读模型滞后与不完整 scope**：`skipped_sessions`、权限不可读、扫描期间 watermark 前进都会让快照不完整；`Unknown` 会降低可用性，但把它当“无冲突”会造成实际双写。
7. **外部对象版本/TOCTOU**：provider 的 etag/updated_at 不稳定或不可得，读取到派发之间仍会漂移；portfolio claim 不是执行锁，无法防止绕过 portfolio 的直接写。
8. **跨 principal/租户的授权模型未验证**：同 tenant/workspace 内 claim 最小暴露、跨租户不扫描；没有真实多租户事故报告或规范可依。
9. **Saga 补偿可能不可行**：已 push/已部署/已发消息的副作用无法语义回滚；这类 Work 的 merge/split/archive 只能排队或要求人工补偿。
10. **用户审批疲劳/绕过**：合并/拆分/归档的确认可能被习惯性同意；审批绑定版本与 watermark 只能防漂移，不能防误点。
11. **PM/Worker 自报不可靠**：MAST 的 step repetition、information withholding、ignored input、verification 缺陷都会污染关系；observed/confirmed 门禁能挡住一部分，但不能覆盖未观测的语义依赖。
12. **迁移与回滚**：v3 账本、用户覆盖层、旧二进制不兼容；备份/恢复演练不足会在升级时丢关系或 Work。
13. **评测语料偏差**：真实重复 Work 稀少，注入语料可能不 representative；人工标注冲突对存在主观性，precision/recall 只能作为产品门禁，不是普适结论。
14. **Work 模型仍在演进**：`fork_reference/import`、跨 Work 并行、acceptance gate 尚未落地；portfolio 的接口可能需要跟随 ledger/acceptance 的 schema 调整。
15. **没有直接先例**：没有找到 agent 产品按外部对象身份自动发现重复 Work 的实现，也没有 Work 级合并迁移验收的产品机制；D3/D4/D7/D8 的收益与误报率必须由 Kiana 自己的评测证明。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 核查规则执行说明：`exists=false` 或 `claim_status=wrong` 的来源不作为设计依据；`wrong` 的 SSI 条目只采用核查修正后的机制描述，不采用原错误数字。`partial` 条目按修正后的措辞使用（GitHub merge queue 无每小时上限；Terraform 页面不承诺报出持锁者信息；Kubernetes 多租户删去“光谱式/不是安全边界”表述；SLSA 的 `runDetails` 字段结构按修正）。未核实事项统一放在本节的“未核实附录”，不支撑任何决策。

1. [已核实] Kiana Work 领域规格。`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:11,147,163-166,211-217`（`work_uid` 全局身份；fork/reference；W1–W6，尤其 W5 Run 不跨 Work 迁移、W6 不静默删除；实现状态：`fork_reference/import` 未实现、跨 Work 并行未实现）。
2. [已核实] Kiana Work 图投影。`crates/kiana-session/src/subagent/work_graph.rs:1-12,55-80,146-180,334-358`（只读 CQRS 投影；“这里没有引入调度器或队列”；节点只有会话内 `work_id`、无 `work_uid`；`WorkGraphSet` 按父会话分组、`skipped_sessions` 只计数、空图取不到）。
3. [已核实] Kiana Work 账本。`crates/kiana-session/src/subagent/work_store.rs:980-1026,1028,1075,1099,1635,1685,1705,1746`（`WorkHeader` 字段；`new_work_uid`；`tip_run`；`is_writable_by`；`list_all_sessions`；`graph_set`；`create_work`；`fork_work`）。
4. [已核实] Kiana 请求投影与 Work 上下文。`crates/kiana-session/src/work_context.rs:370,606,762,813,846,896`（`scope_projection`；焦点 marker；`<work-context>` 附件；无 portfolio 片段）。
5. [已核实] Kiana 全局硬约束。`CLAUDE.md` 硬约束 #1–#6；`docs/implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md`；`docs/implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md`（持久化 JSON 必须走 `kiana-json`；单线程 LocalSet；取消用 `CancellationToken`，不用超时替代）。
6. [已核实] 组合验收设计。`/tmp/kplan/work-design/modules/16-acceptance-gate.md:20-21,78,370-401`（`ComposedCandidate`；组合树重跑；成员/base 变化整批 `Superseded`；独立验收不是组合可落地）。
7. [已核实] Work 调度器设计。`/tmp/kplan/work-design/modules/10-work-scheduler.md:45,86,1339,1516`（优先级不由被调度者定义；共享资源锁的优先级继承；新 `kiana-scheduler` crate；v1 串行与 lane 落地）。
8. [已核实] Work 内任务图设计。`/tmp/kplan/work-design/modules/06-plan-task-graph.md:47,71,240,446,687,812`（四类边；Merge 节点组合版本验收；`observed_writes`；运行时越界写升级冲突）。
9. [已核实] open-swe merge queue（本地快照）。`/home/ctyun/code/kiana/reference_project/open-swe/openswe/merge_queue/store.py:977-1032,2236-2251`；`.../merge_queue/admission.py:17,114-175`；`.../docs/MERGE_QUEUE.md:28-34,196-210`（声明式 PR 依赖；`request_key` 幂等；DFS 环检测；`_ready` 绑定 head/base/policy，admission 年龄 120 秒；一个 PR 一个活跃请求；快照不作为测试证据）。
10. [已核实] open-swe projects（本地快照）。`/home/ctyun/code/kiana/reference_project/open-swe/openswe/projects/store.py:1-9,61,175,358`；`.../threads/access.py:1-60`；`.../threads/summary.py:188-192`（project 只是命名文件夹；“who may read a thread is decided by the thread alone”；repo 归属冲突；悬空 project id）。
11. [已核实] open-swe succession 与 pins（本地快照）。`/home/ctyun/code/kiana/reference_project/open-swe/openswe/threads/succession.py:6-17,22,46,50`；`.../threads/pins.py:9-56`（`succeeded_by` 指针；metadata 复制排除 run/runtime/sandbox 键；per-user pin 有序列表；只有已 pin 可重排）。
12. [已核实] open-swe 外部对象绑定（本地快照）。`/home/ctyun/code/kiana/reference_project/open-swe/openswe/source_context.py:80-106`；`.../linear/session.py:12-13`（Linear/GitHub issue 与 PR 绑定；同一 issue 的第二次 session 是“new conversation”，不按对象去重）。
13. [已核实] Claude Code Task 关系（本地快照）。`/home/ctyun/code/kiana/reference_project/ClaudeCode/src/utils/tasks.ts:84-85,92,102,471-481,541-593,618-657`；`.../tools/TaskUpdateTool/TaskUpdateTool.ts:50-54,300-322`（`blocks/blockedBy` 双向物化；claim 返回 `blocked` 与 `blockedByTasks`；每任务一文件 + lockfile）。
14. [已核实] Claude Code worktree 隔离（本地快照）。`/home/ctyun/code/kiana/reference_project/ClaudeCode/src/utils/worktree.ts:902,1058,1144`；`.../tools/AgentTool/AgentTool.tsx:99-100`；`.../tools/AgentTool/prompt.ts:272`（临时 worktree；无跨 agent 文件/分支重叠检测；清理 fail-closed）。
15. [已核实] DBOS fork/rewind 与幂等（本地快照）。`/home/ctyun/code/kiana/reference_project/dbos-transact-py/dbos/_dbos.py:3289,3367-3398`；`.../dbos/_sys_db.py:2630-2716`；`.../dbos/_enqueue_options.py:46-55`（fork 新 workflow ID + `forked_from`；rewind 保留 ID；`workflow_id_reuse_policy`/`deduplication_id`）。
16. [已核实] Codex `RepositoryIdentity`（本地快照）。`/home/ctyun/code/kiana/reference_project/codex/codex-rs/git-utils/src/worktree.rs:14-23,34-90`；`.../utils/cli/src/shared_options.rs:70-72`（`common_dir + relative_cwd + primary_root`；gitdir/commondir 反向链接校验；拒绝 symlink `.git`；`linked_worktree_cwds`）。
17. [已核实] Graphiti 边的时间语义（本地快照）。`/home/ctyun/code/kiana/reference_project/graphiti/graphiti_core/edges.py:236-252`（`expired_at` 事务时间；`valid_at` 事实开始；`invalid_at` 事实结束；“soft deadlines are not invalid_at”）。
18. [已核实/修正] GitHub merge queue：组合版本验证。https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue 。修正：机制描述正确（`merge_group` 临时分支、与最新 base 及队列前项一起验证、失败移出并重建组）；原文不存在“每小时合并上限 1–100”；两个 1–100 分别是 build concurrency（最多派发的 merge_group webhook 数）与 merge limits（同时合并进 base 的 PR 批量最小/最大值），不是每小时限速。
19. [已核实] Jira issue link types。https://support.atlassian.com/jira-software-cloud/docs/link-issues/ （成对正/反向词表；建立链接不自动改工作流状态或自动完成对方；内置含 blocks/duplicates/clones/relates to，另有可配置对）。
20. [已核实] Temporal ParentClosePolicy。https://docs.temporal.io/parent-close-policy （TERMINATE 默认、ABANDON、REQUEST_CANCEL；按 child 配置；作为启动选项）。
21. [已核实] Temporal WorkflowId 与 namespace。https://docs.temporal.io/workflow-execution/workflowid-runid ；https://docs.temporal.io/namespaces （同 namespace 内 Open 执行唯一；`WorkflowIdReusePolicy`；不同 namespace 可同名；跨 namespace 通过 Nexus 受控调用）。
22. [已核实] Argo Workflows synchronization。https://argo-workflows.readthedocs.io/en/latest/synchronization/ （mutex/semaphore；namespace + key；等待队列 priority 降序再 creation time；只有队首尝试获取）。
23. [已核实] Linear project dependencies。https://linear.app/docs/project-dependencies （project 间 end→start；展示连线/红色违规；不自动改状态、不自动解锁、不阻止保存）。
24. [已核实] Sentry Merging Similar Issues。https://docs.sentry.io/product/issues/grouping-and-fingerprints/ （合并指纹组；保留原指纹；可 unmerge；不影响未来 issue 创建；作用于分组层）。
25. [已核实] GitHub issue dependencies / sub-issues。https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/creating-issue-dependencies ；https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/adding-sub-issues （Blocked by/Blocking；手动解除；无自动级联；sub-issue 最多 8 层、每父最多 100）。
26. [已核实] Kubernetes DRA ResourceClaim。https://kubernetes.io/docs/concepts/scheduling-eviction/dynamic-resource-allocation/ （Pod 引用 ResourceClaim/Template；共享 = 引用同一 claim；DRA 不支持抢占，高优先级 Pod 等待）。
27. [已核实/修正] Terraform state locking。https://developer.hashicorp.com/terraform/language/state/locking （写 state 前取锁；失败不继续；force-unlock 需唯一 lock ID；警告强制解锁可能多写者。修正：该页未说明会报出持锁者信息，只输出 lock ID）。
28. [已核实/修正] Kubernetes Multi-tenancy。https://kubernetes.io/docs/concepts/security/multi-tenancy/ （namespace 不覆盖 CRD、StorageClass、Webhook 等 cluster-scoped 资源；RBAC/配额/网络策略必需；control plane 与 data plane 隔离分开。修正：原文没有“光谱式/不是安全边界”的表述，只说 namespace-per-tenant 与 virtual control plane-per-tenant 两种主要方式）。
29. [已核实/修正] SLSA Provenance v1.0。https://slsa.dev/spec/v1.0/provenance （in-toto predicate；subject 为 digest map；`builder.id` 单独决定 Build level；external parameters 不可信。修正：`runDetails` 字段为 `builder/metadata/byproducts`，`invocationId` 在 `metadata` 内；`buildDefinition` 还含 `internalParameters`）。
30. [已核实] Bazel hermetic actions / stable inconsistency。https://bazel.build/run/build （hermetic action 只使用声明输入/输出；无 sandbox 不保证 hermetic；stable inconsistency 定义）。
31. [已核实] Gray, Lorie, Putzolu, Traiger. Granularity of Locks and Degrees of Consistency in a Shared Data Base. IFIP Working Conference, 1976, pp. 365–394. locator: http://research.microsoft.com/en-us/um/people/gray/papers/GranularityLocks.pdf （六模式 NL/IS/IX/S/SIX/X；意向锁；S 覆盖子树；SIX=S+IX；加锁自根向叶；DAG 需锁全部祖先；与叶子级 S/X 两阶段锁等价。该 URL 现可能重定向，可读副本：https://web.stanford.edu/class/cs345d-01/rl/Granularity%20of%20Locks.pdf ）。
32. [修正] Ports, Grittner. Serializable Snapshot Isolation in PostgreSQL. PVLDB 5(12):1850–1861, 2012. locator: https://drkp.net/papers/ssi-vldb12.pdf 。修正：机制正确（SIREAD 谓词锁；rw-antidependency；`T1 --rw→ T2 --rw→ T3` 且 T3 最先提交的 dangerous structure；摘要导致假阳性）；原调研数字段落错误（435/422/208 req/s 与 0.004%/0.03%/0.76% 出自 RUBiS Figure 6，不是内存 TPC-B++；DBT-2++ 第 8.2 节只给相对 SI 的百分比；S2PL 序列化失败率为 0.76% 而非 76%）。本文只使用修正后的机制，不引错误数字。
33. [已核实] Khanna, Kunal, Pierce. A Formal Investigation of Diff3. FSTTCS 2007, LNCS 4855, pp. 485–496. locator: https://www.cis.upenn.edu/~bcpierce/papers/diff3-short.pdf （well-separated 反例；不幂等；不稳定；safe τ-respecting + 唯一锚点的充分条件）。
34. [已核实] Garcia-Molina, Salem. Sagas. SIGMOD 1987, pp. 249–259. locator: https://www.cs.cornell.edu/andru/cs711/2002fa/reading/sagas.pdf （补偿是语义撤销；部分结果可被看见；补偿失败会卡住；并行 saga 的 savepoint 依赖与级联补偿）。
35. [已核实] Mokhov, Mitchell, Peyton Jones. Build Systems à la Carte. PACMPL 2 (ICFP), Article 79, 2018. locator: https://www.microsoft.com/en-us/research/wp-content/uploads/2018/03/build-systems-final.pdf （Task/Build 正交；correctness/minimality；topological/restarting/suspending；dirty bit 与 verifying trace；early cutoff；Table 1）。
36. [已核实] Gjengset, Schwarzkopf, Behrens, et al. Noria: dynamic, partially-stateful data-flow for high-performance web applications. OSDI 2018. locator: https://www.usenix.org/system/files/osdi18-gjengset.pdf （partially-stateful dataflow；状态可驱逐并重建；在线改图；跨查询共享计算；5× 手工优化 MySQL 基线）。
37. [已核实] Liu, Fang, Qian. When Agent Context Goes Stale: Incoherence in Volatile Agent Context. arXiv:2610.05281, 2026. locator: https://arxiv.org/abs/2610.05281 （observation 绑定来源；检测变化；refresh/annotate/suppress；ConcordBench 三种模型一致、recover 计数匹配 oracle、比最强非 oracle 基线少 46.4% token）。
38. [已核实] Xiong, Zhang, Gu, et al. TRACE: Governing Memory Validity in Evolving Multi-Agent Systems. arXiv:2609.33517, 2026. locator: https://arxiv.org/abs/2609.33517 （重入作为 temporal memory admission；departure checkpoint 对账；bounded Return View；ManBench-Return 92.6–98.3% valid availability、98.4–99.5% invalid rejection；STALE Type II +22.3/+18.5/+27.5 分；约 2.3× token）。
39. [已核实] Zheng, Hou, Yang, Zhang, Huang. Semantic Context Handoff with On-Demand Evidence for Long-Horizon Agents. arXiv:2611.24357, 2026. locator: https://arxiv.org/abs/2611.24357 （state-evidence separation；证据按需恢复；150-task SWE-bench Pass@1 80.0%→86.9%；完整系统少 43% token、41% wall-clock）。
40. [已核实] Kim, Gu, Park, et al. Towards a Science of Scaling Agent Systems. arXiv:2512.08296, 2025. locator: https://arxiv.org/abs/2512.08296 （260 配置、6 benchmark、5 架构、3 模型家族；相对单 Agent +80.8% 到 −70.0%；R²=0.373/0.413；87% held-out 选对最优架构；无集中验证时错误传播更严重）。
41. [已核实] Cemri, Pan, Yang, et al. Why Do Multi-Agent LLM Systems Fail? arXiv:2503.13657, 2025. locator: https://arxiv.org/abs/2503.13657 （MAST-Data 1600+ 轨迹、7 框架、14 模式/3 类、Cohen's κ=0.88；FM-1.3 step repetition、FM-2.4 information withholding、FM-2.5 ignored input、FM-3.2/3.3 verification 缺陷；性能收益常常很小）。
42. [已核实] Da Silva, Borba, Maciel, et al. Detecting Semantic Conflicts with Unit Tests. JSS 2024 / arXiv:2310.02395. locator: https://arxiv.org/abs/2310.02395 （51 个 merge 场景、80+ 对改动；28 个语义冲突中最佳配置只检出 9 个）。
43. [已核实] Zheng, et al. Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena. arXiv:2306.05685；Wang, et al. Large Language Models are not Fair Evaluators. arXiv:2305.17926. locator: https://arxiv.org/abs/2306.05685 ；https://arxiv.org/abs/2305.17926 （GPT-4 与人类一致率 >80%；position/verbosity/self-enhancement 偏差；换序可使 Vicuna-13B 在 80 条中 66 条击败 ChatGPT）。
44. [已核实] Huang, Chen, Mishra, et al. Large Language Models Cannot Self-Correct Reasoning Yet. ICLR 2024 / arXiv:2310.01798. locator: https://arxiv.org/abs/2310.01798 （无外部反馈的 intrinsic self-correction 在推理上不可靠，性能有时下降）。
45. [已核实] Agent2Agent (A2A) Protocol Specification v1.0.0. locator: https://a2a-protocol.org/latest/specification/ （任务状态含 SUBMITTED/WORKING/COMPLETED/FAILED/CANCELED/INPUT_REQUIRED/REJECTED/AUTH_REQUIRED；contextId 分组；referenceTaskIds；无前置条件/执行依赖/排序机制；取消不保证成功）。
46. [已核实] Letia, Preguiça, Shapiro. CRDTs: Consistency without concurrency control. arXiv:0907.0929, 2009. locator: https://arxiv.org/abs/0907.0929 （并发操作可交换、无需协调即收敛；Treedoc 例子；无实验数字）。
47. [已核实] Weng, Yang, Fu, Pan, Lv. When Retrieval Hurts Code Completion: A Diagnostic Study of Stale Repository Context. arXiv:2605.14478, 2026. locator: https://arxiv.org/abs/2605.14478 （17 个签名变更案例 × 5 仓库；stale-only 15/17 与 13/17 过期引用；无检索 0/17 过期但仅 1/17 通过；Jaccard 75.0%）。
48. [已核实] Satish, Sinha, Kawada, Yadwadkar. Beyond Token Savings: A Systematic Study of Context Compression in LLM Agents. arXiv:2609.32961, 2026. locator: https://arxiv.org/abs/2609.32961 （近 35,000 次 run、3 个模型、SWE-bench Verified + Terminal-Bench 1.0；某些策略 token 约 1/3 但慢 20–80%；成功率相近的策略解题子集不同）。
49. [已核实] Lindenbauer, Slinko, Felder, Bogomolov, Zharov. The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management. arXiv:2508.21433, 2025. locator: https://arxiv.org/abs/2508.21433 （masking 成本约减半、solve rate 相当或略高；hybrid 比 masking 省 7%、比 summarization 省 11%）。
50. [已核实] Priority inversion（含 1997 Mars Pathfinder）。locator: https://en.wikipedia.org/wiki/Priority_inversion （高优先级等低优先级持锁者；中优先级抢占持锁者；priority inheritance / priority ceiling；引 Lampson & Redell, CACM 1980）。
51. [已核实] Phantom deadlock 与分布式死锁检测。locator: https://en.wikipedia.org/wiki/Deadlock_(computer_science) （phantom deadlock 定义：异步观察/消息延迟导致的误报；wait-for graph、edge chasing、超时法；false positive/negative）。
52. [已核实] Richardson. Pattern: Transactional outbox. locator: https://microservices.io/patterns/data/transactional-outbox.html （数据库与消息/第二存储无法原子双写；同事务 outbox + relay；至少一次、消费端按消息 ID 幂等）。
53. [已核实] Yan (Cognition). Don't Build Multi-Agents. locator: https://cognition.com/blog/dont-build-multi-agents （subagent 丢失共享决策上下文；“Actions carry implicit decisions, and conflicting decisions carry bad results”；主张单线程 agent + 历史压缩）。
54. [已核实] Anthropic. How we built our multi-agent research system. locator: https://www.anthropic.com/engineering/multi-agent-research-system （多 Agent 约 15× chat token、单 Agent 约 4×；内部研究评测高 90.2%；BrowseComp token 解释 80% 方差；编码任务可并行部分少）。
55. [已核实] 用户设计想法总览。`Kiana_Work_设计想法总览.md`（用户输入；同助手、Work 为中心、PM 动态组队、组合版本验收、三臂评测）。
56. [已核实] 用户对话记录。`Kiana_Work_对话记录.md:1637,1653,2470,2518-2522,2537,2644-2651`（B/C 可并行；避免重复劳动；PM 决定并行/缺事实/验收；先单 Worker；按交付物并行、先冻结接口；组合版本验收）。

### 未核实附录（不支撑决策）

以下事项在本次调研中未能核实，或没有可引用的一手来源；只作为风险与后续工作记录，**不作为任何设计决策的依据**。

- U1 Dagster asset staleness 传播与 asset checks 绑定语义：docs.dagster.io 重定向后 404，未能确认。
- U2 Devin 的 per-session VM/快照隔离、MultiDevin 并行任务的文件冲突处理与重复任务检测：官方 sessions 页 404，仅有介绍页。
- U3 Bazel action 输出冲突检测与远程缓存冲突语义：可访问文档未确认“两个 action 产出同一输出路径时如何报错/覆盖”。
- U4 Terraform Cloud 按 workspace 的 run 串行化/队列策略：run queue 页 404；只核实了 state locking。
- U5 Linear issue 级 relations：`linear.app/docs/issue-relations` 两次 404；只核实 project-level dependencies。
- U6 GitHub issue dependency 的跨仓库语义、是否影响 merge queue/auto-merge：已打开文档未说明。
- U7 没有找到任何 agent 产品按“声明的外部对象身份（repo/branch/PR/deploy/account）”自动发现重复 Work 的证据；open-swe 每次请求新建 thread，Copilot/Codex 每个任务独立 workspace，Sentry 只合并 issue 分组。portfolio 的自动去重没有直接先例。
- U8 没有找到把两个已完成 Work 合并、同时迁移双方验收记录与证据的产品机制；DBOS fork 只处理执行状态，open-swe succession 只换 thread，Sentry 只合并分组。Work 级合并的可逆性、证据归属与验收保持方式无先例。
- U9 open-swe merge queue 的依赖只在同一仓库、同一队列的 PR 之间；跨仓库依赖与共享部署/账号冲突没有实现证据。
- U10 目标级重复/重叠检测（entity resolution、duplicate issue detection）没有可核实来源；本会话 WebSearch 预算耗尽，未取得 Work 级 precision/recall 基准。
- U11 merge/split 时 budget、evidence、acceptance 的具体迁移规则与代价没有实验或系统论文；Sagas 只给补偿，CRDT 只给可交换条件。
- U12 跨 principal/tenant 的 portfolio 读模型授权与隔离没有找到证据；现有代码只按 parent session 分组，跨会话按 `work_uid` 聚合的权限模型未验证。
- U13 Bayou 的 user-supplied merge procedure 原文未取得（ACM 403、课程 PDF 404），缺少“用户自定义合并过程”的经典依据。
- U14 provenance semirings（Green et al. 2007）未取得（arXiv 号错误、ACM/HAL 403），证据 provenance 标注缺少形式化依据。
- U15 谓词锁原始论文（Eswaran et al. 1976）未取得；phantom/新文件冲突只有 SSI 论文的实现描述支撑。
- U16 pin/deadline/archive 到调度与生命周期的映射没有论文或产品规范证据；“pin 只影响排序、不得绕过资源互斥与 W1/W5”是设计推论。
- U17 没有“谁决定 merge vs queue vs read-only reference”的实证研究；A2A 无依赖概念，SLSA 只管构建 provenance。兼容矩阵 + dangerous structure 的分工是设计推论。
- U18 Diff3、Gray 锁、Sagas、Build Systems à la Carte 都没有实验数字（形式化/框架论文），不能引用吞吐或成功率；Build Systems 的 Table 1 只是机制对照。
- U19 Noria/Concord/TRACE/Handoff/Scaling/MAST 的数字来自各自基准，未在 Kiana Work 负载上复现，跨论文不可直接比较。
- U20 in-toto 原文只下载未读，SLSA v1.0 页面已读；attestation 的签名与验证细节未核实。
- U21 没有 Work 级重复/重叠检测的 precision/recall 基准或真实事故报告，无法给出相似度阈值或误报代价；只能说明通用 LLM 评审有偏差。
- U22 entity resolution/记录去重文献未核实：本会话 WebSearch 配额耗尽，凭记忆尝试的 arXiv 编号（2004.00563、1906.08094）都不是该主题，未引用。
- U23 没有“合并/拆分 Work 时预算、runs、证据迁移”的实证或形式化工作；double counting、acceptance 跨版本污染、预算守恒都没有外部数据。
- U24 没有 agent 平台“两套优先级系统/两套阻塞判定”的专门研究；优先级反转与 phantom deadlock 是 OS/分布式系统类比，缺少 agent 调度场景直接验证。
- U25 增量构建的正式 soundness/completeness（Skyframe 求值语义、rustc incremental、TVCache arXiv 2602.10986）未核实到原文；只读了 Bazel 用户文档的 hermetic action 与 stable inconsistency。
- U26 外部对象（PR/branch/部署/账号）冲突检测的版本语义（etag、updated_at、lease/fencing）没有专门来源；GitHub merge queue 只提供组合验证的间接证据。
- U27 上游 Work 被拒绝、重规划或超预算后，下游应暂停/重规划/继续：没有直接研究；只能从 TRACE 的 re-admission 与 Concord 的失效语义推导，属设计推断。
- U28 没有 agent 产品中 portfolio 读模型/组合视图的对等实现或事故复盘；无法验证“单一账本 + 可重放投影 + watermark”在同类系统中的实际表现。
- U29 Plan-and-Act (ICML 2025) 未核实，与本模块关系较弱，未纳入结论。
