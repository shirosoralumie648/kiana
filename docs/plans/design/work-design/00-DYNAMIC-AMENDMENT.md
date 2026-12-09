# Work 动态架构修订单

> 2026-11-28 · 适用于 WP-D0–D5 与 D7 延期范围。施工顺序及阶段门见[路线图](../../ROADMAP.md)。

## 0. 定位与权威关系

本单修订 [00-OVERVIEW](00-OVERVIEW.md) 的动态架构与首期范围，并裁决 01–31 号历史模块稿的实施取舍。
依据 2025–2026 年 arXiv [动态架构调研](../../../research/work-dynamic-architecture-survey.md)。
调研覆盖 38 篇目标论文，37 篇有本地可复核源码归档，Bud ContextCompact 2.0 待核验。
论文结果按各自端点、预算和任务范围解读，Kiana 的晋升由本地配对验收决定。

动态上下文、路由、失效、预算扩展和企业模块延期以本单裁决为准。
原 31 份模块稿保留为历史设计与兼容细节的来源。原阶段门与前端硬边继续按路线图执行。

四组权威拆分继续有效。

1. **会话与 Work**。会话保存对话及显式焦点，Work 账本独占身份、生命周期与可写 Run。
2. **决策与执行**。模型提出计划与动作，宿主验证、授权、预留预算并提交派工。
3. **对话和检索与事实**。对话、记忆、摘要供候选，运行时证据与版本化 reducer 决定有效性。
4. **提交与验收**。执行方提交候选，独立 verifier 产出绑定版本的裁决，由事务应用。

工程纪律沿用单写者、版本化 CAS、原子账本与 journal、幂等重放、未知即拒绝。
原始证据不可变、内容可寻址，审计可追溯。权限拒绝优先，副作用须能对账。
`run_terminal`、`receipt`、`verdict`、`lifecycle` 四种投影分别保留，UI 只消费权威状态。

## 1. 六条实证铁律

| 铁律 | 首期工程约束 |
|---|---|
| 机械提取 > LLM 摘要 | Rust 直接记录修改路径、退出码、失败尝试与证据索引。摘要仅供导航。 |
| Validity ≠ Compliance | 版本与依赖判定有效性，独立测量模型遵从。可机械判定的前置条件由 dispatch 强制。 |
| KV-Cache 卫生 | epoch 内钉住系统前缀与原生工具 schema 顺序，采集 provider 实际缓存用量。 |
| SingleAgent 默认起点 | 先验图、核对读写兼容宽度及净关键路径收益，再按匹配预算验证委派。 |
| 模型能力分级 + thinking 预留 | 按 provider、物理模型与生效 thinking 配置定档，未知端点走 C1。 |
| 显式冲突退出 + Incumbent 保留 | 冻结规格与只读测试，独立复现冲突后退出。跨波次保留已通过测试的最佳产物。 |

| 排雷项 | 裁决 |
|---|---|
| AgentSpawn | 原型与实证状态未获证实，淘汰权重、阈值和评分路由。 |
| Sculptor | 淘汰零训练通用上下文改写基线。可借只读搜索与精确恢复。 |
| AdaCoM 零训练 | manager 依赖 RL，排除逐步改写历史作为零训练生产基线。 |
| ReFold + Retrieval | 组合实验退化，首期 C2 单用确定性折叠与按 ID 精确恢复。 |
| 逐轮重排 Native Tools | 首个 schema 差异可能触发后续 prefill，采用权限桶与稳定顺序，账单以实测为准。 |
| 精确失效推定遵从 | 行级精度与模型采纳分别验收，必要证据缺失时由宿主阻断派工。 |

## 2. 原模块处置映射

编号沿用原稿。30/31 对应 TUI 与 Desktop 交互，分别随 C/D 落地。

| 模块 | 处置 | 落点与首期边界 |
|---|---|---|
| 01 GoalContract | 改写 | D0 冻结 `must_not`、稳定条款 ID 和带预期 revision 的 `IntentEdit` 墓碑，D2 传播失效。 |
| 02 Work Ledger | 瘦身 | D0/D1 用 v3 薄账本，同事务写 revision、状态和 journal，单机单写者。 |
| 03 Conversation & Focus | 保持 | D1/C 复用显式 Work 焦点，迟到结果进收件箱。 |
| 04 Human Attention | 保持 | D1/C 保留 ACT/ASK/DEFER、显式交接和注意力预算。 |
| 05 PM Orchestrator | 改写 | D1 优先 `SingleAgent`，AdaptOrch 验图后按需准入 `PmWorkers`。 |
| 06 Plan & Task Graph | 改写 | WP09 预留接口，D1 接 ALAS 最小闭包修复与 SyncPlan 等待图。 |
| 07 Worker Delegation | 瘦身 | D1 保留 typed dispatch、代次与回执，委派上限 2 worker。 |
| 08 Worker Runtime | 改写 | D1 复用循环与隔离，单 Agent 与委派共用证据、预算及验收纪律。 |
| 09 Agent Profile & SDK | 保持 | D1/WP13 固定 profile 指纹与结果契约，Work API 待账本定型。 |
| 10 Work Scheduler | 瘦身 | D1 留本地准入、持久 attempt 与安全点；独立重启及团队调度归条件 D5。 |
| 11 Budget Governor | 瘦身 | D0 冻接口，D1 保留预留、结算及独立验收预算，D5 可增加收益曲线。 |
| 12 Context Compiler | 改写 | D2 用 4-Zone 共用编译路径、端点分级、attestation 与容量终检。 |
| 13 Fact & Version Graph | 瘦身 | D0/D2 用来源版本、Concord 及行级依赖传播取代重型通用语义图。 |
| 14 Workspace & Environment | 保持 | D1/D3 保留内容指纹、隔离、受控 verifier 环境及 worktree。 |
| 15 Receipt & Evidence | 保持 | D1/D3 运行时盖章，绑定版本、证据指针与未知项。 |
| 16 Acceptance Gate | 改写 | D0/D3 加 `SpecTestConflict`、只读测试及 Incumbent 保护。 |
| 17 Memory & RAG | 改写 | WP11/D2 对接版本化失效与恢复准入，D3 后可选 SkillGen 离线验证。 |
| 18 Trust Boundary | 保持 | D4 落实单机 TrustLabel、默认拒绝及可信区域隔离。 |
| 19 Approval Center | 瘦身 | D4 复用 WP04 权限规则并落实单次令牌，C 消费审批投影。 |
| 20 Recovery & Failure | 保持 | D1 局部修复保留对账与幂等，D6 收口三源对账和恢复顺序。 |
| 21 Audit & Trace | 改写 | D1 增加 MAST 确定性事件探针，审计不采样，诊断分层。 |
| 22 Eval & Gates | 改写 | D1/D2 增加在线探针对照与四臂消融，D6 收口 gate-record v2。 |
| 23 Change Integration | 保持 | D3/WP20 保留同一 Work 内的组合版本与独立验收。 |
| 24 Identity & Continuity | 推迟至 D7 | [多租户、跨主体转移](modules/24-identity-continuity.md)。本地 `work_uid`、归属与 detached 检查留在首期。 |
| 25 Data Lifecycle | 推迟至 D7 | [全存储 StorageEpoch 注册表](modules/25-data-lifecycle.md)。本地 schema 兼容、迁移与备份演练照常。 |
| 26 Model Capability Fit | 改写 | D2 按端点及 thinking 配置准入 C1/C2/C3，能力资格由配对证据登记。 |
| 27 Notification Delivery | 保持 | D1/C/D 保留本地 outbox、送达回执与 ack 水位。 |
| 28 Work Portfolio | 推迟至 D7 | [跨 Work 组合锁、去重与合并](modules/28-work-portfolio.md)。首期保留单 Work 作用域。 |
| 29 Connector Lifecycle | 推迟至 D7 | [外部 OAuth 与账户凭据生命周期](modules/29-connector-lifecycle.md)。本地效果仍须幂等或可补偿。 |
| 30 TUI Work Interaction | 保持 | C 按 WP21/WP15 v2 消费快照、增量、审批与回执。 |
| 31 Desktop Work Interaction | 保持 | D 按 WP22/WP23/WP24 v2 收口同机多端及 Work v1 只读消费。 |

## 3. D0–D5 阶段与出口

### D0 · 5 组薄内核契约（6–10d）

1. `GoalContract` 带稳定条款 ID、`must_not` 和 `IntentEdit`。删除及替换留墓碑，经确认与 revision CAS 生效。
2. `WorkLedger v3` 定义单写者、顶层 Run、不可变证据引用与同事务 journal。
3. `ObservationRegistry/SourceDep` 定义作用域、来源摘要、可定位范围与归档 ID。
4. 扩展 trait 仅冻结 `ContextCompiler`、`RoutingPolicy`、`FailureProbe`、`BudgetGovernor` 的边界。
5. `VerificationOutcome` 区分 Passed、Failed、Unverifiable 与 `SpecTestConflict`，绑定候选 revision。

出口要求 schema / conformance、v2→v3 迁移 dry-run 与四个崩溃点测试通过，CI 确认同一对象双写为零。
门 A1 解锁 D0，D0 先于 WP12。模块 24/25/28/29 的企业能力统一归 D7。

### D1 · 动态派工与局部修复（25–35d）

- `SingleAgent` 默认。检查 DAG、工件生产者和读写范围，只有兼容宽度、耦合、预算和净关键路径收益达标才准入 `PmWorkers`，最多两个 worker。
- 先持久化 attempt、generation、effect key 和预算，再派发。SyncPlan 用类型化 wait-for 边做确定性检测，环路记录具体 cycle。
- ALAS 由失败、死锁或证据失效播种最小受影响闭包。暂存修复并隔离旧 attempt，校验写域与受保护产物哈希。
  提交时 CAS 核对 plan、intent、workspace 与 generation。CAS 失败重算，越界或超预算则升级或退出。
- MAST 从结构化事件识别无进展重复、不可用交接、提前完成。探针零额外模型调用，事件携带证据引用。

出口要求 8 条确定性不变量及真实二进制 E2E-01..07 通过，覆盖回退、死锁、局部修复和迟到结果。
路由对照预注册，纳入 20–30 个私有任务、k=3。WP12 由 D1/D2 共同交付。

### D2 · 4-Zone 编译与精确失效（12–16d）

| Zone | 内容 |
|---|---|
| A | epoch 内固定系统前缀、有序授权工具 schema、`GoalContract`、`must_not` 和意图 revision。 |
| B | 纯 Rust 机械提取修改路径、测试、失败与证据定位，有界投影保留游标。 |
| C | 共享同一对账视图的可插拔策略。C1 确定性遮蔽，C2 完整消息组折叠与恢复，C3 稀疏状态及有界回放。 |
| D | 近期工具往返、当前输入、待确认及未解决项，均经权限和有效性检查。 |

- 按 provider/物理模型/thinking 配置查档。独立 completion cap 单列并扣减 `max_thinking_reserve`；
  共享 cap 核对它覆盖 thinking 与最低可见回答。完整 envelope 超限或 attestation 不符时零请求。
- Concord 在组装前按文件版本与锚点对账，唯一匹配才修补，歧义或无权读取则抑制。dispatch 前复核快照戳。
- Invalidation Contracts 同事务传播行级版本差异、淘汰过期项并重戳未受影响项，缺必要证据即阻断。
  TRACE 默认做确定性恢复准入，LLM 隐式扫描为有预算上限的可选插件。归档恢复标为历史，当前状态走授权重读。

**最小四臂消融**

| 实验臂 | 配对比较 |
|---|---|
| `O0m+C1` | 预算匹配的 SingleAgent + 确定性遮蔽，主基线。 |
| `O0m+C2_ReFold` | 同组织测折叠与精确恢复。 |
| `O0m+C3_SCH` | 同组织测 SCH 增量及回放协议。 |
| `O1_Adaptive+C2` | 与 C2 单 Agent 臂共享上下文，隔离动态路由效应。 |

`kiana-evals` 从真实会话入口运行。按任务、初始快照、变更日程、物理端点与 seed 配对，
共享工具、权限、verifier 与资源上限，计入协调、执行和验收成本。DeepSeek/Qwen 分端点报告，Claude/GPT 按同门禁单列。
覆盖串行与宽任务、反复压缩、漂移、死锁、恢复、冲突和交接。

出口要求过期事实拦截与无关变更误失效率达标、attestation 不匹配零请求、四臂配对完成。
报告独立验收率、pass^k、cached/uncached input、thinking 与总 tokens、墙钟和实际成本；
假完成与假验收各自对照预注册上限。按端点和任务组判定晋升，门槛于 holdout 前冻结，
同时披露全量、可委派子集与配对不确定区间。未达标维持 `SingleAgent+C1`，C3 协议反复违规回退 C1。

### D3 · 独立验收与 Incumbent 保护（25–35d）

- 按 ImpossibleBench 启发冻结规格、候选、受保护测试及 verifier 环境；测试只读，核对 manifest 与 test provenance。
- 保存 `SUITE_RAN` 与 revision-bound receipt；当前候选的独立 Passed 才可迁移 Accepted。
  独立复现冻结条款与测试的冲突时提交 `SpecTestConflict`，附复现证据并退出给用户裁决。
- PDR 跨波次持久保留已通过测试的最佳 Incumbent 及证据。Judge 可提候选，替换须经同标准独立验收与择优。
- 组合验收按 composite revision 重新核验，保留非编码 oracle 与 `UserAcceptedUnverified` 投影。

出口要求 seeded defect / correct patch 的 false accept / false reject 达标，冻结 task / composite / diverged golden，
跑通非编码 profile，并用回归覆盖冲突退出与 Incumbent 保留。
D3 后可选 SkillGen 离线对比成功与失败轨迹，配对重跑并经独立 holdout 验证净收益，按版本显式挂载。

### D4 · 单机授权、审批与信任（20–25d）

复用 WP04 rule stage，落实 deny 优先、TrustLabel 传播及 egress 默认拒绝。
审批令牌绑定本次执行、作用域、版本及有效期，消费与执行准入原子对账。
跨租户及外部 OAuth 归 D7，本地副作用仍保留幂等或补偿契约。

出口要求单机越作用域、过期 grant、egress 绕过与审批重放全部失败。
B-Hardening 同时收口 WP13 result golden 和 WP20 worktree 隔离。WP13 Work API 待 D1 账本定型，
WP20 须满足 §7（含 WP08 和 WP12）。门 B 与门 A2 均通过后进入 WP21 协议冻结。

### D5 · 有证据才扩展预算（30–40d 条件估算）

默认关闭。仅在 D1–D3 预注册证据成立后触发。

- Elo-per-token 按任务族、端点与 harness 维护 scorer 校准的收益曲线，在拐点比较续跑与独立重启。
- Parallel Agent Teams 用有界小团队共享已评分工件，与等预算独立采样配对，分别计 tokens、金额与耗时。
- 冻结预算、deadline、并发与验收保留量；AgentSpawn 评分策略退出。

出口要求 holdout 达到预注册收益，同时通过预算对账、崩溃点与暂停恢复验证。任一失败保持关闭。
D5、SkillGen 与 D7 均不进入必做阶段门。

### D6 / D7 · 本地收口与企业延期

D6 在 C 出口前完成本地恢复、三源对账、迁移/备份演练，在 D 收口同机多客户端、
gate-record v2、能力台账和真实入口 E2E。WP21 → WP15/WP22 → WP23 → WP24 硬链照常执行。
D7 收纳模块 24/25/28/29 的平台与企业扩展，默认不排期。

## 4. A1/A2 接口清单

门 A1 要求 WP01–07 / WP09 完成、CI 绿及可复现验收证据。A2 可与 B-Core 后半段及 B-Hardening 并行。
门 A2 要求 WP08/10/11/16/17/18 完成及对应验收证据，WP18 是 WP21 硬前置。

1. **WP09**。计划图单一权威，todo 作投影。节点预留 `reads/writes` 路径范围、`WaitFor::{Milestone, ArtifactState}` 与 `policy_ref`，供 AdaptOrch / SyncPlan / ALAS 直接接入。
2. **WP11**。记忆候选绑定 Work、来源版本和依赖，接 Invalidation Contracts 行级淘汰/重戳与 TRACE 确定性恢复准入；过期或未知候选暂停采用。
3. **WP17**。MemTool 活跃集由 Rust 有界、有序驱逐；检索候选经稳定工具入口更新，Native Tools 按权限分桶，权限或准入变化才切 epoch，记录缓存用量。
