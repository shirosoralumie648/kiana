# 02 Work 账本与生命周期（Work Ledger）

## 职责与边界

本模块是 Kiana 五抽象中 Work/Run 的**权威记录层**。它回答一个问题：*「同一件事还是同一件事」在数天、多次重启、多端、fork、导入之后，凭什么成立，以及谁有权改写它。*

**负责：**

| 能力 | 具体内容 |
|---|---|
| 稳定身份 | `work_uid`（全局规范身份，UUID）、`work_id`（会话内 i64 别名）、`run_id`（每次执行唯一）、`conversation_id`（归属） |
| 谱系 | Work → 顶层 Run → child run/attempt（Worker、Sub-PM）→ fork/import 来源链 |
| 单一权威 | header 是状态与身份的唯一权威；同事务 journal 提供完整性与因果证据 |
| 生命周期 | 状态机、转移授权（谁可写）、零 Run Work、resume、close/archive |
| 单写 owner | 本地 flock 租约 + `owner_epoch` fencing；拒绝旧写者 |
| tip 选择 | 以持久化单调 `run_seq` 选 tip，不看墙钟 |
| 分支语义 | `fork_copy` / `fork_reference` / `detached` / `import` |
| 迁移 | v1→v2 的 expand/migrate/contract、外部备份、字节稳定、旧二进制 fail-closed、回滚 |
| 迟到结果 | 归档为历史，不改 header/tip/验收 |
| 创建幂等 | `request_id` + canonical hash 的 get-or-create；`work_uid` 只分配一次 |

**不负责（明确交出去）：**

- 上下文投影与 `<work-context>` 的取舍策略 → `context-compiler`（本模块只提供带 revision/owner/reference 的 header 与引用记录）
- 任务图拆解、并行度决策、重试编排 → `plan-task-graph`
- 「是否真的完成」的判定、证据校验、Verifier 选择 → `acceptance-gate`（本模块只做授权与 CAS，规定「只有 gate 能写 Accepted/Rejected」）
- 崩溃检测、进程存活判断、恢复策略 → `recovery-failure`（本模块提供 journal/revision/`NeedsManualReconciliation` 原语，不自行扫描进程）
- 事件导出、审计归档格式、外部 SIEM → `audit-trace`（本模块产生 durable journal，导出端只读）

**与其他模块最容易混淆的三条边界，写死：**

1. **账本不存证据原文。** 账本存 `session_file` 指针、`evidence_digest`、`result_digest`；证据原文属于执行侧，可被 GC/redact，账本只留 hash 与 tombstone。
2. **账本不是事件溯源系统。** journal 用于对账和审计，**不用于重放重建状态**。重放会把模型与工具的非确定结果重新解释一遍，得到另一个世界。
3. **账本不替用户做验收。** 「提交」是 Worker 的事，「接受」是 gate + 用户的事，账本负责让这两件事不能互相冒充。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 想法 | 出处 | 在本模块的落点 |
|---|---|---|
| 用户体感一直在和同一个助手说话，系统内部围绕可持续 Work 组织 | 用户明确（11-08 上下文构建、11-25 dot 对话） | 身份与 header 分离于会话文件；跨重启/多端用 `work_uid` |
| PM 只思考指挥，自己决定用多少人；复杂项目可有一层 Sub-PM | 用户明确（11-25 dot 对话「它自己来决定需要多少员工」） | D3 顶层 Run + child run，显式深度上限 |
| 提交 ≠ 验收；旧 Run 晚到作为历史保存 | 用户明确（历史规格与建议，设计想法 §4） | D4 迟到归档、D5 只有 gate 能 Accepted |
| 事实复用要又准又快，借助版本控制/增量失效 | 用户明确（11-25 dot 对话） | header `revision`、`run_seq`、验收绑定 `artifact_digest + criteria_hash` |
| 单一可写 Work owner、引用只读、fork 默认复制新 Work | 历史规格（V1.1 裁决，对话记录） | D6、D7 |
| 同一 Work 审批前后保持同一 Run | 历史规格（V1.1 裁决） | D5：审批是同一 Run 的子状态，不建 continuation Run |
| 「一个 Work 最多一个非终态 Run」与动态用人存在接缝 | 用户/历史规格自己点出的接缝（设计想法 §4） | D3：顶层唯一、child 可并行 |
| 显式焦点，无焦点不默默回落全历史 | 历史规格（V1.1 裁决） | 账本提供 `focus` 所需 header；`WorkFocusRequired` 由 context 层执行 |
| `work_uid` 全局、`work_id` 会话内、`run_id` 每次执行唯一 | 历史规格 + 现状代码（`WORK-DOMAIN-MODEL` §1） | D1 |
| 创建幂等：`request_id`/dedupe key + canonical request hash，`work_uid` 只分配一次；创建与首次派发同一幂等边界 | **本模块调研新增**（现状 `CreateWork` 无此机制） | D1 |
| header revision 与 journal 同事务，journal 不领先；三源不一致冻结对账 | **本模块调研新增** | D2 |
| `run_seq` 取代墙钟选 tip；迟到结果只归档 | **本模块调研新增**（现状按 `finished_at_ms`） | D4 |
| `owner_epoch`/writer fencing；明确不做多副本可写 | 调研新增（用户问 6 的直接回答） | D6 |
| fork 必须指定 run 边界；`fork_reference` 带 revision/epoch 标注 | 调研新增（现状 fork 复制全部 runs） | D7 |
| 迁移 expand/migrate/contract + 外部备份 + hash + restore 演练 | 调研新增（现状只有文档内 `legacyBackup`） | D8 |
| close/archive 两阶段 + finalizers + GC 保留策略 | 调研新增 | D9 |
| 创建授权分档：narrowing 自动、expansion 需用户批准 | 调研新增（用户问 9 的直接回答） | D10 |

**说明：** 本节的「调研新增」不是用户已拍板的产品需求，而是本模块为了回答九个关键问题必须补充的工程机制；它们各自在 D1–D10 里有反面证据与备选，可被证伪。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Temporal | `WorkflowId` 与 `RunId` 分离；`WorkflowIdReusePolicy` 有四个值（`AllowDuplicate`、`AllowDuplicateFailedOnly`、`RejectDuplicate`、`TerminateIfRunning`）；`WorkflowIdConflictPolicy` 默认 `Fail`，`UseExisting` 返回现有 open execution 的 Run Id | 身份与执行分离；创建冲突必须显式化；run 复用策略由调用方声明而不是默认宽容 | Temporal 用事件历史重放恢复状态，我们不采用；`TerminateIfRunning` 对长期 Work 过于粗暴；WorkflowId 复用面向短生命周期 workflow，不是「多天同一件事」 |
| Temporal Child Workflows | `ParentClosePolicy`：`Terminate`（默认）/`RequestCancel`/`Abandon`；父 Continue-As-New 不携带 child；文档建议单个父不超过 1,000 个 child | 父子关闭策略显式化；child 数量要有限制 | 「1,000」是运维建议，不是语义保证；child 结果不回写父状态，只作为父的输入 |
| Temporal Continue-As-New | 关闭当前 Execution，以同一 WorkflowId 开新 Execution，形成 Execution Chain | 「链」的概念；旧段可归档 | 它不是「调用方仍视为同一个 Workflow Execution」——它是链上的新 Execution。「同一件事」必须由上层 Work 承担，这正是本模块存在的理由 |
| Restate | invocation target 或 idempotency key 可用时生成确定性 `InvocationId`，否则随机；冲突时返回已有调用/错误 | 幂等键 → 确定性身份；冲突要给 typed error 而不是静默复用 | 不照搬 durable execution journal 作为状态源；我们只要它的「确定性身份」思想 |
| DBOS | `workflow_id` 已占用时：默认返回现有执行；reject 模式抛 `DBOSWorkflowIDInUseError`；dedup 默认 reject；return-existing 会丢弃新参数 | 创建去重要有显式模式；参数不一致必须报错 | DBOS 不建模「长期 Work + 多次 Run」；workflow_id 全局唯一，而我们需要 `work_uid` + 会话内 `work_id` 双层 |
| Claude Code bridge | 每次 `/bridge` 注册都递增 `worker_epoch` | owner 注册必须带 epoch，旧写者天然失效 | 单客户端场景，没有多端写冲突 |
| Codex app-server | `last_turn_id` 含、`before_turn_id` 不含；被引用的 turn 不能 in progress；ephemeral/persisted 分离；`attach_to_source` | fork 边界用「含/不含」游标表达；非终态不能作为边界；快照与临时态分离 | thread 是对话，不是 Work；没有验收/审批/保留期 |
| opencode | `Session.create` 用 `input.id ?? new ID`，先查 store，已存在直接返回；并发投影输家抛 `SessionAlreadyProjected` 后返回现有身份（「The existing Session identity wins」） | 身份先行；并发创建时「已有身份获胜」 | 只有一个 Session 生命周期，没有 Run 谱系与验收 |
| A2A | `contextId` 分组、`taskId` 标识；terminal task 不能 restart，细化在同 `contextId` 下新建 Task；`INPUT_REQUIRED`/`AUTH_REQUIRED` 是 interrupted 状态；artifact 版本由客户端维护 | 终态不可重启；「继续」= 同上下文新任务；interrupted ≠ terminal | 没有本地 durable 账本、fork、保留期；artifact 版本语义外包给客户端 |
| Kubernetes | finalizers 两阶段删除；ownerReferences（跨 namespace 引用视为不存在）；resourceVersion 乐观并发（客户端有责任在更新时携带） | 两阶段删除；引用失效语义；CAS 更新 | 不用 controller 的 reconcile 循环去「修正」header——那会与单写 owner 冲突 |
| Git worktree | 共享 object store，`-d` 只是 detach HEAD；工作区独立 | fork 共享不可变历史、不共享可变工作区；边界是一个 commit | 没有生命周期、审批、owner；worktree 的「一次性」是使用习惯，不是页面承诺 |
| GitHub Actions | workflow run 与 `run_attempt` 分离，attempt 从 1 开始 | 「同一逻辑执行、多次尝试」的词汇与展示 | attempt 是重试同一执行，不是并发 child；不能直接套到 PM 并行 |
| Chubby / ZooKeeper | Chubby 的 lock-delay 上限 1 分钟，用于排空旧 holder 的在途写；ZooKeeper 写比读贵（13 服务器约 460k/8k ≈ 57.5x，3 服务器约 87k/21k ≈ 4.1x） | lease + 接管延迟；写放大要正视 | Chubby 的 1 分钟是它自己的工程取值，不是普适常量；ZooKeeper 的 50x 只在特定规模成立 |
| Lamport / Kleppmann | 逻辑时钟定义因果；fencing token 单调递增，存储端拒绝旧 token | 用 `run_seq`/`owner_epoch` 取代墙钟；旧 token 一律拒绝 | 逻辑时钟不提供全局实时，只提供因果与单调 |
| Stripe idempotency | key ≤255 字符；至少保留 24h；同 key 并发冲突不保存结果；参数不一致报错 | canonical 参数 hash；冲突要分「进行中」与「参数不一致」 | 它是 HTTP 请求级，不是长期 Work；24h 后同 key 可以再来一次 |
| Fowler Parallel Change | expand → migrate → contract 三阶段，旧路径在契约阶段才删 | v1→v2 迁移阶段划分 | 原文说「不 contract 会更糟」用的是 *might*，不是必然；不能当成保证 |
| GitLab 2017 | 四种恢复手段三种不可用；约 6 小时快照、约 18 小时停机、约 5000 projects / 5000 comments / 700 users 受影响 | 备份必须演练，备份存在 ≠ 可恢复 | 不能把「我们有备份」当作迁移安全的论据 |

## 研究证据（支持 / 反面，分开列）

### 支持

- **多 Agent 收益由任务结构与协调开销决定，不由 Agent 数量决定。** Scaling Agent Systems 在 260 个配置、6 个 benchmark、3 个 LLM family、5 种架构上给出 +80.8% 到 −70.0% 的跨度（R²=0.373，调整后 0.413）[37]。→ 账本必须把「谁在协调谁、边界在哪」结构化成数据，而不是让协调只存在于 prompt 里。
- **多 Agent 失败可归类，且协调类失败占比高。** MAST 基于 1600+ traces、7 个框架归纳 14 种 failure mode、3 大类；150 条人工标注 κ=0.88 [38]。→ 账本要能回答「这个结果属于哪个 Run、哪个 attempt、谁派的」，否则失败无法归因。
- **恢复能力可以被独立测量。** AgentRewind 在 MettleBench（82 个任务，来自 5 个 benchmark）上把恢复率从 8.0% 提到 30.0%，其 87.8/94.3 分数仅在 GPT-5.4 + mini-SWE-agent 配置下成立 [39]。→ 恢复指标必须绑定配置，不能拿单一分数当结论。
- **提交与验收必须分离。** Agentless 在 SWE-bench Lite 上 32.00%、96 fixes、$0.70，说明「廉价、结构化、可复现的检查」本身就能产出价值 [42]。→ 账本把 `Submitted` 与 `Accepted` 分成两个状态是必要的，不是形式主义。
- **旧工具观察会过期。** Concord 在受控实验中显示文件改变后工具观察需要更新，并报告 46.4% 的 token 减少、40/40 的恢复计数 [43]。→ 验收与证据必须绑定 `artifact_digest + workspace_revision`。
- **压缩旧观察有收益，但不能藏掉最新失败。** The Complexity Trap 报告 masking 把成本大约减半而 solve rate 持平或略高，hybrid 方案 −7%/−11% [44]。→ 迟到结果归档而不是删除；最新失败必须可见。
- **append-only 大顺序写在日志结构存储上有带宽优势。** LFS 报告 65–75% 的带宽利用率，唯一明显例外是「随机写后顺序读」[45]。→ journal 用分段追加、header 用小文件原子替换，避免每次写整个历史；但不能把 LFS 的结论直接推广到 JSON 小写入。
- **逻辑时钟与 fencing 是成熟机制。** Lamport 1978 定义因果序 [24]；Kleppmann 描述 fencing token 由存储端拒绝旧 token [25]。→ `run_seq` + `owner_epoch` 有理论支撑。
- **接管延迟能排空旧 holder 的在途写。** Chubby 的 lock-delay 上限 1 分钟 [22]。→ owner 接管需要 delay，且 delay 应可配置而不是照抄 1 分钟。
- **备份必须演练。** GitLab 2017 事故中四种恢复手段三种不可用 [27]。→ 迁移验收包含 restore drill。

### 反面

- **Continue-As-New 不提供「同一执行」语义。** 它是 Execution Chain 上的新 Execution [12]。→ 任何「用 Run 复用冒充 Work 身份」的方案都不成立，Work 必须是独立一层。
- **更多 Agent/Run 不自动更好，最差可到 −70%。** Scaling Agent Systems 的负向配置 [37]；Anthropic 的多 Agent 研究报告约 15x chat token（单 Agent 约 4x），编码类并行收益更少，subagent 同步、lead 不能 steer [40]。→ 顶层只允许一个活跃 Run，child 并行必须有上限与深度限制。
- **上下文碎片化与隐式决策冲突是真实失败源。** Cognition 明确描述 context fragmentation 与 conflicting implicit decisions，主张默认单线程 + 压缩，子 Agent 拿完整 trace [41]。→ 单写 owner + 单一 header，避免两个执行者各自持有「当前目标」的不同版本。
- **多 Agent 的验证失败并不因增加执行者而消失。** Magentic-One 的失败模式里 persistent-inefficient-actions 最常见、insufficient-verification-steps 次常见，stall 阈值 ≤2；其 GAIA 38.00±5.5 与 AssistantBench 27.7±6.5 来自 GPT-4o+o1，WebArena 32.8±3.2 来自 GPT-4o，不是同一配置 [36]。→ 账本无法替代 acceptance-gate；它只能保证「谁在什么版本上宣布了什么」。
- **幂等实现很容易静默丢参数。** DBOS 的 return-existing 会丢弃新参数 [15]；Stripe 同 key 并发冲突时不保存结果 [29]。→ 必须做 canonical hash 比对，并显式区分 `InProgress`。
- **「同一 uid 两个写者」会导致真实数据丢失。** GitHub 2018-10-21 事故事发时 fail-forward，2018-10-22 16:24 UTC 副本同步后才成功 failover 回原拓扑；一个繁忙集群上有 954 条未复制写，降级 24h11m，分区 43s，约 200k webhook 因 TTL 丢弃 [26]。→ 不做多副本可写；单写 + fencing。
- **fsync 错误不可忽略。** 「Files are hard」/fsyncgate 的经验（原文日期 2015-12-13）：JFS 24.4%/ext3 22.1% 是 Gunawi FAST '08 的「忽略错误码比例」，**不是磁盘故障率**；5–20% 磁盘两年内至少一次错误、0.5%/年静默损坏；PostgreSQL 12 起 fsync 失败直接 PANIC [31]。→ 账本写入必须在 fsync 失败时拒绝提交，而不是「写完了但没落盘」。
- **文件系统语义不可假设。** flock 的独立 open fd 互不影响，但同进程锁可能互相阻塞；NFS 2.6.12+ 用 fcntl 模拟、SMB 5.5+ 用字节范围锁且为 mandatory 语义；没有跨文件系统保证 [28]。→ 检测到网络 FS 就降级只读或 fail-closed，不宣称安全。
- **消费者产品的 Work 机制没有官方文档。** ChatGPT Work、Grok、dot 的行为只能从界面观察，未核实 [52]。→ 不作为设计依据，只在产品体验上做参考。

## 设计决策（D1, D2...）

### D1 身份与创建幂等：`work_uid` 是规范身份，也是创建幂等键

**决策**

1. `work_uid`（UUID，当前实现为 v4）是全局规范身份，跨会话、fork（copy 会换新 uid）、import、重启保持不变；`work_id`（i64）只是会话内别名，任何跨会话引用必须用 `work_uid`；`run_id`（UUID）每次执行唯一，永不复用。
2. 创建接口为 `create_work(CreateWorkRequest { request_id, canonical_request_hash, owner, objective, ... })`，**单事务 get-or-create**：
   - 按 `(owner_conversation_id, request_id)` 查索引；
   - 命中且不可变字段 hash 一致 → `Existing(header)`，零写入；
   - 命中但 hash 不一致 → `CreateConflict { existing, mismatched }`，零写入；
   - 未命中但目标 `work_uid` 已存在 → `WorkUidTaken`；
   - 未命中 → 在同一事务内分配 `work_id`、写入 header、写 journal、更新 dedupe 索引，返回 `Created`。
3. `work_uid` 只在首次成功提交时分配一次。**`create_and_begin` 是复合 op**：header 插入与首个 Run 插入在同一 durable 事务里，要么都成立，要么都不成立。
4. 事件触发/导入必须携带预注册的 `request_id`；没有 `request_id` 的创建请求一律拒绝（`MissingRequestId`），不允许「随机生成一个」。
5. `work_uid` 跨会话的全局唯一性由 UUID 随机生成保证（碰撞概率可忽略）；跨会话**发现**由派生索引 `WorkIndex`（work_uid → session_dir/owner/revision）提供，该索引可重建、非权威。

**理由**

- 会话内 `work_id` 会随会话迁移/复制漂移，不能作为幂等键；重复用户意图、CLI 与 desktop 同时创建、事件重投都要求「同一个请求得到同一个 Work」。
- 现状把 `allocate_work_id` 与 `create_work` 分成两个事务（`crates/kiana-session/src/agent_session/work_api.rs:26,52`、`work_store.rs:1705,2015`），中间崩溃会产生孤儿 id 或「有 id 无 header」；单事务直接消除这类中间态。
- `work_uid` 只分配一次，才谈得上「同一件事还是同一件事」。

**依据** [15][18][29][13][2][9]

**反面证据与应对**

- DBOS 的 return-existing 会静默丢弃新参数 [15] → 我们用 canonical hash 比对，不一致必须 `CreateConflict`。
- Stripe 同 key 并发冲突不保存结果 [29] → 我们保存一个 `pending_create` 意图记录（同事务），第二个请求得到 `InProgress { request_id }`，客户端可重试；不允许「无记录地并发两次创建」。
- 事件重投没有原生 request id → 要求上游在事件里带 dedupe key；缺失即拒绝，宁可失败也不重复建 Work。
- UUID 理论上可碰撞 → 碰撞时 `WorkUidTaken`，创建失败而不是覆盖；概率极低，不做额外机制。

**被否决的备选**

- 以 `work_id` 作幂等键：会话漂移后失效。
- 以 `conversation_id + objective hash` 作隐式键：合法的「同目标重开」会被误合并成同一 Work。
- 先 `allocate` 再 `create` 两事务：孤儿 id，且中间态无法回滚。
- 创建与首次派发分离：会出现「Work 已建但从未派发」的窗口，重投时会再建一个。

### D2 header 单一权威 + 同事务 journal；三源不一致的裁定

**决策**

1. **header 是状态与身份的唯一权威。** 每次变更在同一个 durable 事务内完成：`header.revision += 1`，并写入一条 `JournalRecord { work_uid, revision, prev_revision, op, actor, owner_epoch, at_ms, payload_hash }`。
2. **journal 不领先 header。** journal 记录的 revision 永远 ≤ header.revision；不存在「journal 有、header 没有」的已提交状态。实现上用「近期 journal 与 header 同文档、冷 journal 分段」：分段文件只搬运**已经提交**的条目（fsync 后才提交移除它们的 header 版本），崩溃后按 `(work_uid, revision)` 去重，重复段无害。
3. 布局（单会话账本目录）：
   - `ledger.json`：`version=3`、`works: {work_uid → WorkHeader}`、`create_index`、近期 journal（有界）、`segments` 清单；
   - `journal/<work_uid>/<from>-<to>.jsonl`：只追加、带 sha256、只含已提交 revision；
   - `refs/<work_uid>.json`：只读引用；
   - `migration/works-v1.backup.json`：迁移前外部备份；
   - `owner.lock` / `owner.json`：flock 租约（沿用现状会话目录）。
4. **三源不一致的裁定规则（写死，不留「看情况」）：**

| 不一致 | 裁定 | 动作 |
|---|---|---|
| `header.revision` ≠ journal 末条 revision（journal 落后） | header 赢状态，journal 输完整性 | 进入 `NeedsManualReconciliation`，冻结写（只允许 `ResolveReconciliation`），**不静默重放、不 last-write-wins** |
| header 记录了某 segment，但文件缺失/哈希不符 | 数据丢失 | `JournalGap`，只读导出，`NeedsManualReconciliation` |
| session file 缺失但 header 是 Running | 执行侧证据缺失 | 交给 `recovery-failure` 落定 interrupted；账本不改 header 自身，只接受其 `FinishRun(recovered=true)` |
| session file 内容与 `result_digest` 不符 | result 赢状态 | session file 标 `evidence_mismatch`，不作为验收证据 |
| journal 有历史但 header 已 Accepted | header 赢 | 不改验收；journal 仅作审计 |

5. **事件（`WorkEventSink`）不是权威。** 事件是投影/审计的派生流，可以丢、可以重发；丢事件不影响账本正确性。

**理由**

- 纯事件溯源重放要重新执行模型/工具，非确定；纯 header 又没有历史，事故无法复盘。同事务 journal 同时给出「当前状态」与「为什么变成这样」。
- 现状 `WorkEventKind` 的注释已经承认它是 best-effort、非权威（`work.rs:9`），但账本没有任何 durable 变更日志（`work_store.rs` 无 journal/revision 字段），所以「谁在什么时候改了 header」无法回答。
- 三源（header / journal / session file）必然会在崩溃后不一致，必须事先规定赢家，否则每次事故都是一次临时决策。

**依据** [1][2][3][12][24][31]

**反面证据与应对**

- 同文档 journal 会放大写放大（LFS 的结论只适用于大顺序写，小 JSON 随机写不便宜 [45]）→ 近期 journal 有界 + 冷分段 + header 小文件原子替换；用 profile 测每次 finish 的写字节数，超过阈值就提前分段。
- 「journal 不领先」比「允许领先再修」实现更难 → 用「segment 先落盘、header 后提交移除」的顺序保证：segment 里的条目在写它之前就已提交，故永不领先。
- 三源收敛算法没有直接研究证据 [53] → 本文把它标为设计判断；用故障注入 + 状态机参考实现做等价性测试（见验证 T17）。
- 冻结写会让用户暂时无法操作 → `NeedsManualReconciliation` 必须在 UI 上可见，并提供 `ResolveReconciliation` 导出/修复路径，而不是静默卡死。

**被否决的备选**

- event sourcing 重放作为状态源：非确定、成本高、与 LocalSet 单线程执行模型冲突。
- header 与 journal 分事务写：必然出现 journal 领先或 header 领先，二者都要额外修复逻辑。
- 用 session 文件对账覆盖 header：会话文件是执行产物，不是账本。
- 不写 journal、只靠事件流：事件可丢，审计断链（现状）。

### D3 顶层 Run 唯一，child run/attempt 并行

**决策**

1. 每个 Work **至多一个非终态顶层 Run**：`active_run_id` 用 CAS 设置；第二个顶层 `begin_run` 返回 `ActiveRunExists { active_run_id }`，**不返回 `Existing`**（现状的别名 bug 见 §8）。
2. Worker 与 Sub-PM 是 `parent_run_id` 指向顶层 Run 的 **child run**，可并发，不占 `active_run_id` 槽。每个 child 有独立的 `run_id`、`state`、`result`、`approval_id`、`terminal_seq`。
3. child 记录 `run_kind ∈ {Worker, SubPm}`、`depth`、`parent_close_policy ∈ {Cancel, Abandon, Await}`。顶层 Run 终止时按策略处理 child；`SubPm` 可再挂 child。
4. `max_depth` 默认 2（PM → Sub-PM → Worker），硬上限可配置；每个 Work 的 child 总数上限可配置（默认 32，避免 Temporal 式 1,000 的运维问题）。
5. **审批绑定 `(run_id, attempt, owner_epoch, request_digest)`**，不绑 `tip_run`。审批在哪个 Run 上发起，就只能作用在那个 Run；Run 进入终态后审批自动 `Expired`。
6. child 的完成只写 child 记录与回执，**不改 header 的 lifecycle**；是否把 child 结果并入提交由顶层 Run 决定。

**理由**

- 这同时满足两个看似冲突的要求：Work 只有一个「当前执行」可供审批、预算、证据归属；PM 又能动态并行。
- 如果放宽为多个顶层非终态 Run，`active_run_id`、审批、预算、`Submitted` 判定都会失去单一锚点；如果改成「单 Run 内部内存 attempts」，崩溃即丢，且无法独立审计。
- 审批绑 Run 而非 tip，避免「审批时 tip 是 A，批完 tip 变成 B」的错绑。

**依据** [11][14][37][40][2][8]

**反面证据与应对**

- Anthropic 报告约 15x token、编码并行收益少、subagent 同步且 lead 不能 steer [40] → 默认 `max_depth=2`、child 数上限、并行只在 `plan-task-graph` 判定有收益时开启；账本不主动鼓励并行。
- Scaling Agent Systems 最差 −70% [37] → 并行度不是账本决策，但账本要能让评测按「单 agent / PM+单 Worker / PM+并行」三组切分统计。
- Temporal 建议单父 ≤1,000 child [11] → 我们取更小的默认上限并允许配置；超限返回 `ChildLimitExceeded`。
- child 并发会让取消与预算复杂 → child 共享 Work 级 `CancellationToken` 树与 token budget；父终止显式 cascade，不依赖超时。
- child 结果可能被误当验收依据 → child 结果只进 `RunRecord.result`，验收只认顶层 Run + gate 的 `VerificationRecord`。

**被否决的备选**

- 多个顶层非终态 Run：审批/预算/证据归属全部失锚。
- 单 Run 内部内存 attempts：崩溃丢失、不可审计、与「每次执行唯一 run_id」冲突。
- 无限递归 Sub-PM：成本与协调开销不可控，负面证据充分。

### D4 tip 选择与迟到结果：`run_seq` 取代墙钟

**决策**

1. header 持久化单调 `run_seq: u64`，每次 `begin_run` 在同一事务内 +1，并写入 RunRecord。
2. **tip = `active_run` 若存在，否则 `max(run_seq)` 的终态 Run。** `finished_at_ms`/`updated_at_ms` 只用于展示，不参与选择。
3. `finish_run` 必须携带 `(run_id, expected_revision, expected_epoch, terminal_seq)`：
   - `target == active_run_id` 且 revision/epoch 匹配 → 写 `Terminal{result, terminal_seq}`，清 `active_run_id`，header 从 Running/AwaitingApproval → Submitted；
   - target 不是 active，或 revision/epoch 不匹配，或 Run 已终态 → 写该 Run 的 `LateResultArchived { result_digest, finished_at_ms, source, archived_reason=late }`，**不改 header、不改 tip、不影响验收、不新增 Run**。
4. `finish` 幂等键为 `(work_uid, run_id, terminal_seq)`；同一键重复提交返回 `NotApplied` 且零写入。
5. resume 不重启旧 Run：新建 `run_id`，写 `retried_from = 旧 run_id`，旧 Run 保持终态。

**理由**

- 墙钟会跳变（NTP、跨端、休眠恢复），现状 `tip_run` 取 `finished_at_ms` 最大（`work_store.rs:1075-1090`），在时钟回拨时会把旧 Run 当 tip。
- 迟到结果是真实存在的：后台任务、恢复后的旧进程回写、跨端补交。用户明确要求「旧 Run 晚到作为历史保存」。
- `terminal_seq` + revision/epoch 把「重复提交」和「迟到提交」区分开。

**依据** [24][25][1][2][7]

**反面证据与应对**

- `run_seq` 需要分配事务正确，否则并发 begin 重号 → `begin_run` 必须走 header CAS + revision；重号直接 `RevisionConflict`。
- 迟到归档可能被误认为有效结果 → 归档记录带 `archived_reason=late`，验收路径显式拒绝 `LateResultArchived`；UI 折叠在「历史」区。
- 历史数据里没有 `run_seq` → 迁移时按 `(finished_at_ms, run_id)` 稳定排序一次性回填，并在迁移记录里注明回填规则；回填只做一次。

**被否决的备选**

- 继续按 `updated_at_ms` 选 tip：墙钟不可靠。
- 按 `run_id` 字典序/ULID 时间戳：依赖生成时钟，跨端仍不可靠。
- 直接丢弃迟到结果：违反用户明确要求，且丢失审计证据。
- 用 `terminal_seq` 当 tip 依据：它只用于幂等，不表达先后。

### D5 生命周期与零 Run：谁能写哪个转移

**决策**

1. 状态：`Open / Running / AwaitingApproval / Submitted / Accepted / UserAcceptedUnverified / NeedsManualReconciliation / Rejected / Closed / Archived`。
2. 转移表（写入口即授权）：

| 从 | 事件 | 到 | 谁可写 | 条件 |
|---|---|---|---|---|
| Open | `BeginRun`（顶层） | Running | owner 会话中的 PM/用户 | 无 active run |
| Open | `RequestClose` | Closed | 用户 | 零 Run 或无 active run |
| Running | `BeginApproval` | AwaitingApproval | 该 Run 的执行者 | 同一 `run_id` |
| AwaitingApproval | `GrantApproval` | Running | 用户/授权审批者 | 同 `run_id` + 同 `owner_epoch` + `request_digest` 匹配 |
| AwaitingApproval | `FinishRun(Failed/Denied/Expired)` | Submitted | owner 写者 | 同 `run_id` |
| Running | `FinishRun(terminal)` | Submitted | owner 写者 | 同 `run_id`、revision/epoch 匹配 |
| Running | 恢复判定 outcome unknown | NeedsManualReconciliation | `recovery-failure` 经账本 API | 附 `outcome_unknown` 事实 |
| Submitted | `BeginRun`（resume） | Running | PM/用户 | 新 `run_id` + `retried_from` |
| Submitted | `DecideAcceptance(Pass)` | Accepted | **仅 acceptance-gate** | `VerificationRecord` 绑定 `(work_uid, run_id, artifact_digest, criteria_hash)` |
| Submitted | `DecideAcceptance(Fail)` | Rejected | **仅 acceptance-gate** | 同上 |
| Submitted | `UserAcceptUnverified` | UserAcceptedUnverified | **仅用户** | 记录风险确认与 actor |
| Accepted/Rejected | `RequestClose` | Closed | 用户/保留策略 | 无 active run |
| NeedsManualReconciliation | `ResolveReconciliation` → Closed/Archived | 用户（需导出证据） | 必须带 resolution 说明 |
| Closed | `Archive` | Archived | 保留策略/用户 | finalizers 清空 |
| Archived | GC | tombstone | 策略 | 保留期满 + 审计 pin 解除 |

3. **零 Run Work 合法且可长期存在**：`/work create` 只建 header，不建 Run；`list` 必须显示「未开始」；超过阈值（如 30 天无 Run）标记 `stale` 并提示，但不自动删除。
4. **验收后的 Work 不可原地重开。** `Accepted`/`Rejected` 是 Work 级终态；继续工作 = `fork_copy` 新 Work（保留 `forked_from`）。里程碑级验收是 Run 级 `VerificationRecord`，不改变 Work 生命周期。
5. `NeedsManualReconciliation` 是**冻结态**：只能被人工 `ResolveReconciliation` 推进到 Closed/Archived，不自动演进、不自动重试副作用。

**理由**

- 「提交 ≠ 验收」「Worker 不能自己盖章」是用户明确要求；用状态机 + 写入口白名单把这条规则从 prompt 约定变成结构性约束。
- 零 Run Work 是 `/work create` 与「先想清楚再开工」的产品基础，不能因为「没 Run 就不算 Work」把它删掉。
- 已验收内容不可变，才能让验收绑定版本这件事有意义。

**依据** [1][6][7][8][14][2]

**反面证据与应对**

- 零 Run Work 可能变僵尸 → `stale` 标记 + 列表排序 + 可 close；不自动删除（删除是用户决定）。
- `UserAcceptedUnverified` 会被误读成「已验收」→ 它是独立状态值，UI 不显示为绿色通过，且必须显示风险确认人。
- 拒绝后不可原地重开可能让用户觉得麻烦 → 继续工作用 fork_copy，谱系保留，成本一次点击。
- `NeedsManualReconciliation` 冻结可能让 Work 永久卡住 → 提供 `ResolveReconciliation` 导出+关闭路径，并在 doctor/CLI 里可见。

**被否决的备选**

- Worker 直接写 `Accepted`：违反核心产品规则。
- 把 `NeedsManualReconciliation` 当自动重试状态：可能重复副作用。
- 终态 Run restart：复用 `run_id` 会破坏幂等与审计。
- Accepted 原地 reopen：验收绑定的版本会失效，历史被改写。

### D6 单写 owner / epoch：明确不做多副本可写

**决策**

1. 同一 `work_uid` 在任一时刻只有一个可写 owner。本地实现沿用并强化 `DurableSessionStore` 的 `owner.lock` + `owner.json` flock；同一进程内所有写 op 串行提交。
2. header 增加 `owner_conversation_id`、`owner_epoch: u64`、`writer_id`、`lease_expires_at_ms`。每个写 op 带 `expected_epoch`；epoch 不匹配 → `WorkOwnerSuperseded`，**零写入**。
3. 只有显式 `ClaimOwner` 才能提升 epoch：需要旧 lease 过期 + `lock_delay`（默认 2s，可配置；不照抄 Chubby 的 1 分钟），并写审计。
4. 打开账本前检测文件系统类型：NFS/SMB/overlay 等不保证 flock 语义的挂载 → 只读模式或 fail-closed（`UnsafeFilesystem`）。不宣称在网络 FS 上安全。
5. **desktop / CLI / TUI / RPC 必须走同一个 owner 进程**（daemon 或带 flock 的单一入口）。只读 CLI（`kiana work list/show`）不抢 owner lease，直接读快照；发现另一个活进程持锁时 exit 3（对齐 WP24）。
6. **明确不做多副本可写，也不做跨副本自动合并。** 同一 `work_uid` 出现两份可写账本视为事故：拒绝打开、导出两份供人工 diff。

**理由**

- 跨端写入口是分叉的主要来源；账本状态（生命周期、验收、审批）不是 CRDT，无法合并。
- 只有 owner + epoch 才能在「旧进程恢复后继续写」时安全拒绝，而不是靠 revision 猜测。
- 现状已有 flock 租约，但没有 epoch：旧进程只要拿到锁就能写，无法区分「合法接管」与「僵尸回写」。

**依据** [25][22][26][28][13][2][9]

**反面证据与应对**

- 本地 flock 在 NFS/SMB 上语义不同：NFS 2.6.12+ 用 fcntl 模拟，SMB 5.5+ 是字节范围锁且 mandatory，没有跨 FS 保证 [28] → 检测并拒绝，不假装支持。
- 没有 owner 服务时，跨机器单写无法保证 → 首期只承诺「单机多进程」；跨机器通过显式 import/reference，不共享可写目录。这是已知限制，写进风险。
- `lock_delay` 延长故障恢复 → 默认 2s 并允许调；宁可短暂不可用，也不接受双写。
- 离线复制的 session 目录无法检测（两台机器都认为自己持有同一 uid）→ 禁止直接复制 session 目录作为同步手段；import 必须走账本协议并生成新 uid 或只读引用。
- Chubby 的 1 分钟是它自己的取值 [22] → 不当作普适常量。

**被否决的备选**

- 多副本可写 + 冲突合并：生命周期与验收无法 merge。
- 纯 CAS（只比 revision）无 epoch：旧进程可以用过期 revision 重放写。
- 只靠 UI 单实例：CLI/RPC 可以绕过。
- 用文件 mtime/pid 判活：不可靠，且跨容器无意义。

### D7 fork / reference / detached / import

**决策**

1. `fork_copy`（默认）：
   - 必须显式边界：`through_run_id`（含）或 `before_run_id`（不含）；边界 Run 必须终态，非终态 → `BoundaryNotTerminal`；
   - 复制 header 快照 + 边界内 runs + `run_seq` 前缀，**新 `work_uid`**，重新绑定 `work_id`/`owner_conversation_id`/`parent_run_id`；
   - 清空 approvals、未消费 token、pid/background 信息；保留 `forked_from = { source_work_uid, boundary_run_id, source_revision }`；
   - 源 Work 记 `was_forked_from` 与引用计数（供 UI 展示，不阻止源 GC；源 GC 后 fork 仍可独立工作）。
2. `fork_reference`（显式只读共享）：不改 uid，写 `WorkReference { source_work_uid, owner_conversation_id, revision, owner_epoch, visibility }`；进入请求时标注 `source=work_reference, owner, revision`；**引用不可写**，写操作返回 `WorkReferenceReadOnly`。
3. `detached`：源不可读、owner 不匹配或用户显式 detach → 引用标 `detached`；**不注入上下文、不阻止用户清理源**；detached 不是错误状态，是「这份引用不再指向可验证的源」。
4. `import`：同 `work_uid` 且 owner 匹配 → 转为 `WorkReference`；owner 不同 → 新 `work_uid` + `imported_from`；目标 uid 已存在且不是同一来源 → 拒绝覆盖。恢复的 Work 重置 retention 锚点（不继承旧机器的保留倒计时）。
5. **绝不 merge 两个可写账本**：发现同一 uid 两份可写 → abort，提示改用 `fork_copy` 或人工 diff。

**理由**

- 伪共享的根因是「两个写者共享同一 uid」；状态分叉的根因是「复制后仍带源身份（work_id/owner/审批）」。
- 用户明确要求 fork 默认复制新 Work；只读共享必须显式。

**依据** [17][14][20][19][7][8][1]

**反面证据与应对**

- 引用计数会阻止 GC → 引用带 TTL 与显式释放；owner 可强制 detach 并记审计，不静默留引用。
- 复制全部 runs（现状）会让 fork 体积膨胀、把无关历史带进新 Work → 必须选边界；默认 `through_run_id = tip`。
- fork 后旧审批仍可见会造成误批 → 复制时清 approval，只在 audit 里保留引用。
- import 覆盖同名文件很方便但危险 → 一律拒绝覆盖。
- K8s 的跨 namespace ownerReferences 视为不存在 [19] → 我们的 `detached` 采用同一语义：源不可达时引用失效，而不是无限重试。

**被否决的备选**

- 复制同 uid（现状评审已放弃）：直接违反 W1，制造两个写者。
- `fork_reference` 可写：等于共享账本，回到多写者。
- import 直接覆盖同 uid 文件：不可回滚，且破坏身份唯一性。
- fork 不设边界：无法回答「这个 fork 从哪一刻开始」。

### D8 v1→v2 迁移与回滚

**决策**

采用 **expand → migrate → contract** 三阶段：

1. **Expand**：新二进制写 `works`（v2/v3），`records` 变为只读镜像；文档 `version` 升级；旧二进制读到高于自己支持的 version 必须 **fail-closed**（拒绝读写并提示回滚），不得降级解释。
2. **Migrate**：
   - 先导出外部 `migration/works-v1.backup.json`（临时文件 → fsync → rename → dir fsync），记录 `sha256`；
   - 在**同一 durable 事务**内把每条 v1 record 转成 `WorkHeader`（`terminal → Submitted`、`legacyResumedFrom`、`nextWorkId`），写 `migration { fromVersion, toVersion, oldHash, newHash, timestamp, writerVersion, backfillRules }`；
   - 双读校验：逐条比对迁移前后可映射字段；不一致则整体回滚（不提交）；
   - 幂等：重复执行得到相同 `newHash` 时不写；不同则报 `MigrationDiverged`。
3. **Contract**：删除 `records` 镜像与兼容分支，文档版本升到最终值；contract 之后只能通过 v2→v1 导出回滚，不能降级读写。
4. **字节稳定**：所有落盘 JSON 走 `kiana-json`（`stringify`、`sort_js_keys`、`format_js_number`）；`work_id` 等 i64 一律字符串化（现状 `encode_header` 已这么做，但用的是 `serde_json::to_value`，需整改）。fixture 必须覆盖：`work_id > 2^53`、缺 `nextWorkId`、损坏记录、resume 链、空 `works`、多 Work 共享 `nextWorkId`。
5. **回滚**：提供 `kiana work migrate --rollback`，用外部 backup + 原 writerVersion 重建 v1；CI 每次迁移测试都执行一次 restore drill，并校验字节与迁移前完全一致。

**理由**

- CLAUDE.md 硬约束 1：已持久化数据必须迁移、版本化、可回滚。
- 现状 `ensure_works_migrated`（`work_store.rs:214-255`）只在同一文档里写 `legacyBackup` 与 `{fromVersion,toVersion,recordCount}`：没有外部备份、没有 old/new hash、没有 timestamp/writerVersion，文档一旦损坏则备份同归于尽；`recordCount` 也无法证明内容一致。
- 字节稳定是回滚与 diff 的前提；现状 `serde_json::to_value` 绕过 `kiana-json`，键序/数字格式不受控。

**依据** [1][32][27][2][6][33]

**反面证据与应对**

- 外部 backup 与文档事务不同原子 → backup 先落盘并 fsync，再提交事务；backup 失败即中止迁移。
- 旧二进制「给出回滚提示」做不到（旧版本不认识新 version，只会报错）→ 我们能保证的是 fail-closed 与文档化提示；用旧版本二进制跑 fixture 验证「拒绝而非误读」。
- F1 的两版本窗口（10–20 分钟，且限于不涉及 reorganization 的典型变更 [33]）只是类比，不能证明 JSON 迁移的字节稳定 → 我们用 golden hash 测试证明，不引用 F1 当证据。
- Fowler 原文说「不 contract 会更糟」是 *might* [32] → 我们把 contract 设为显式阶段，不假设它必然安全。
- GitLab 2017 证明备份存在不等于可恢复 [27] → restore drill 进 CI，失败即阻断。

**被否决的备选**

- 原地改写 `records`：不可回滚。
- 只保留文档内 `legacyBackup`：单点损坏即全丢。
- 不做 version gate：旧二进制会把 v2 当 v1 解释，产生静默错误。
- 迁移时重排键/改数字格式：字节不稳定，diff 与回滚失效。

### D9 close / archive / GC 与证据保留

**决策**

1. **两阶段关闭**：`RequestClose` 只写 `deletion_requested_at` + `finalizers = [evidence_export, references_released]`，对象仍可读；finalizer 全部清空后才进入 `Closed`，再按保留策略 `Archived`。
2. `Accepted` / `Submitted` 的证据 pin 到审计期满；pin 未解除时 GC 不得删除对应 session file/artifact。
3. archive manifest 记录 `work_uid`、tip `run_id`、`evidence_digest`、`archive_hash`、`policy_version`；GC 自身写审计事件（journal + 导出）。
4. `redact_evidence`：保留 sha256，删除原文/销毁加密密钥；账本留 tombstone（`work_uid`、状态、hash、删除原因），保证「曾经存在」可查。
5. 默认保留：archived Work 90 天、accepted evidence 365 天。这是**配置策略**，不是研究结论；需评测后调参。
6. finalizer 卡住时：超时告警，但**不自动跳过**；只有用户显式 `ForceClose` 并记录审计才可越权删除。

**理由**

- 审计要求与磁盘/隐私要求天然冲突，必须显式两阶段，而不是「删除时顺手清理」。
- CNIL 的删除实践表明：使数据「practically inaccessible」（销毁密钥、密文不可解）可作为删除的一种实现，但不等于完全合规 [48] → 我们用 redact + tombstone 而不是假装「删干净」。

**依据** [19][48][27]

**反面证据与应对**

- 90/365 天没有研究依据 → 标为 policy；默认值写进配置，评测阶段按实际磁盘与审计需求调整。
- finalizer 永久卡住 → 超时可见 + 告警；force 路径存在但必须留痕。
- 引用计数导致无法 GC → 与 D7 的 TTL/强制 detach 联动。
- 「归档」被误当「删除」→ UI 与 CLI 明确区分 archived（可读、可导出）与 tombstone（只剩 hash）。

**被否决的备选**

- 直接删除：丢证据，审计断链。
- 永久保留：磁盘不可持续（全量测试曾有 100GB 级占用教训）。
- 自动压缩证据原文：未经用户同意的证据改写，风险高于收益。

### D10 谁有权创建 Work：授权分档与审计

**决策**

1. 创建分三档：
   - **用户显式创建**（CLI/TUI/desktop/RPC）：基线允许，记 `created_via=user`；
   - **narrowing 创建**：PM/Sub-PM 在父 Work 的 `scope`、`budget`、`ttl`、`max_depth` 内创建 child Work 或 child run → 自动允许，记 `authorization=parent_scope`；
   - **expansion 创建**：创建独立 Work、长期 Work 或超出父 scope 的 Work → **必须用户批准**（`ApprovalRef`），否则 `CreateDenied`。
2. 事件触发/导入：必须带预注册 dedupe key；只能引用既有 Work 或按预授权模板创建；不能自由新建长期 Work。
3. `created_by` 不可变；创建记录同时写 `actor`、`authorization`、`request_id`、`policy_decision`、`approval_id`。Run 记录 `initiated_by`、`initiated_via`。
4. 重跑权限看 **creator 的授权或显式 delegation**，不看当前触发者。
5. 这是结构性 gate（在 `create_work` 内部执行），不是 prompt 约定；PM 无法通过改写提示绕过。

**理由**

- 用户明确问「PM 能否在用户不知情下创建长期 Work」。如果答案是「能」，Work 会静默增殖，用户失去对「现在有哪些事」的掌控。
- 但全部创建都要批准会让 PM 无法工作；narrowing/expansion 分档是唯一同时满足两者的结构。

**依据** [47][48][7][8][2]

**反面证据与应对**

- consent 模型没有实证 → 先用保守默认（expansion 必问），评测打扰率；若打扰过高再放宽，而不是先放宽。
- OWASP LLM06 页面**没有**「限制 agent/tool 创建」的建议，最接近的是避免 open-ended extensions / 限制 LLM extension 功能 [47]（此条已修正，不能拿它当直接依据）→ 我们的 creation gate 标为设计判断，依据是 EchoLeak（CVE-2025-32711，arXiv:2509.10540）展示的过度代理风险，而不是 OWASP 的明文建议。
- 审批会成为瓶颈 → narrowing 自动允许 + 审计；只有 expansion 打扰。
- PM 可能把 expansion 拆成多个 narrowing 绕过 → 父 scope/budget/ttl 是硬约束，超限即 expansion；账本记录 `policy_decision` 供审计。

**被否决的备选**

- 全部创建都需批准：PM 无法动态组队，产品体验崩塌。
- 全部自动允许：长期 Work 静默增殖，用户问题 9 无解。
- 以 prompt 约定替代 gate：可被绕过，不可审计。

## 数据结构与接口草图（Rust 风格伪代码）

```rust
// ---- 身份 ----
pub struct WorkUid(pub Uuid);   // UUID；随机唯一，不用时间排序
pub struct WorkId(pub i64);     // 会话内别名，禁止跨会话引用
pub struct RunId(pub Uuid);
pub struct OwnerEpoch(pub u64);
pub struct Revision(pub u64);

// ---- header：唯一权威 ----
pub struct WorkHeader {
    pub schema: u16,                 // 目标 3
    pub work_uid: WorkUid,
    pub work_id: WorkId,
    pub conversation_id: SessionId,
    pub owner_conversation_id: SessionId,
    pub owner_epoch: OwnerEpoch,
    pub revision: Revision,
    pub run_seq: u64,                // 单调，begin_run 时 +1
    pub active_run_id: Option<RunId>,
    pub state: WorkLifecycle,
    pub reference_only: bool,
    pub detached: bool,
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: AcceptanceCriteria, // frozen + criteria_hash
    pub forked_from: Option<ForkOrigin>,   // { source_uid, boundary_run_id, source_revision }
    pub imported_from: Option<ImportOrigin>,
    pub parent_work_uid: Option<WorkUid>,
    pub created_by: Actor,
    pub created_via: CreatedVia,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub retention: RetentionPolicy,
    pub finalizers: BTreeSet<Finalizer>,
    // 首期与现状一致：RunRecord 随 header 存，保证 begin/finish 单事务。
    // 若实测「单会话 Work 数 × Run 数」导致写放大不可接受，再拆成不可变 sidecar
    // （request/result 文件）并在 header 里只留 RunSummary；需配套 commit manifest。
    pub runs: BTreeMap<RunId, RunRecord>,
}

pub struct RunRecord {
    pub schema: u16,
    pub run_id: RunId,
    pub work_uid: WorkUid,
    pub run_seq: u64,                 // 与 header 同一事务分配
    pub kind: RunKind,                // TopLevel | Worker | SubPm
    pub parent_run_id: Option<RunId>,
    pub depth: u8,
    pub parent_close_policy: ParentClosePolicy, // Cancel | Abandon | Await
    pub state: RunState,              // Pending | Running | AwaitingApproval | Terminal
    pub approval: Option<ApprovalRef>,
    pub request: WorkRequest,         // 快照
    pub result: Option<WorkResultRef>,// 指针 + digest，不内嵌大证据
    pub retried_from: Option<RunId>,
    pub terminal_seq: u32,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub session_file: Option<PathBuf>,
}

pub struct ApprovalRef {
    pub approval_id: ApprovalId,
    pub run_id: RunId,
    pub attempt: u32,
    pub owner_epoch: OwnerEpoch,
    pub request_digest: [u8; 32],     // 审批针对的那一版请求
}

pub struct WorkReference {
    pub source_work_uid: WorkUid,
    pub owner_conversation_id: SessionId,
    pub revision: Revision,
    pub owner_epoch: OwnerEpoch,
    pub visibility: Visibility,       // ReadOnly | Detached
}

// ---- 操作 ----
pub enum WorkOp {
    CreateWork(CreateWorkRequest),
    CreateAndBegin { create: CreateWorkRequest, run: BeginRunRequest },
    BeginRun(BeginRunRequest),
    FinishRun(FinishRunRequest),
    BeginApproval { work_uid: WorkUid, run_id: RunId, expected_revision: Revision, expected_epoch: OwnerEpoch, digest: [u8; 32] },
    DecideApproval { approval_id: ApprovalId, decision: ApprovalDecision, expected_epoch: OwnerEpoch },
    DecideAcceptance { work_uid: WorkUid, run_id: RunId, verdict: Verdict, binding: EvidenceBinding, verifier: VerifierId },
    UserAcceptUnverified { work_uid: WorkUid, run_id: RunId, risk_ack: RiskAck },
    SetLifecycle { work_uid: WorkUid, next: WorkLifecycle, expected: WorkLifecycle, expected_revision: Revision, expected_epoch: OwnerEpoch },
    RequestClose { work_uid: WorkUid, expected_revision: Revision, expected_epoch: OwnerEpoch },
    ResolveReconciliation { work_uid: WorkUid, resolution: Resolution, evidence_export: PathBuf },
    Fork(ForkRequest),
    ClaimOwner { work_uid: WorkUid, expected_epoch: OwnerEpoch, lease_ms: u64 },
    Archive { work_uid: WorkUid, manifest: ArchiveManifest },
}

pub struct CreateWorkRequest {
    pub request_id: RequestId,             // 幂等键，必填
    pub canonical_hash: [u8; 32],          // 不可变字段的规范化 hash
    pub owner_conversation_id: SessionId,
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: AcceptanceCriteria,
    pub created_by: Actor,
    pub authorization: Authorization,       // User | ParentScope{parent_uid} | Approval{id}
    pub work_uid_hint: Option<WorkUid>,     // 仅 import/replay 使用
}

pub enum CreateOutcome {
    Created(WorkHeader),
    Existing(WorkHeader),
    InProgress { request_id: RequestId },
    Conflict { existing: WorkHeader, mismatched: Vec<&'static str> },
    WorkUidTaken { work_uid: WorkUid },
}

pub struct BeginRunRequest {
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub kind: RunKind,
    pub parent_run_id: Option<RunId>,
    pub expected_revision: Revision,
    pub expected_epoch: OwnerEpoch,
    pub request: WorkRequest,           // 含 request hash
}

pub struct FinishRunRequest {
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub expected_revision: Revision,
    pub expected_epoch: OwnerEpoch,
    pub terminal_seq: u32,
    pub result: WorkResultRef,
}

// ---- journal ----
pub struct JournalRecord {
    pub schema: u16,
    pub work_uid: WorkUid,
    pub revision: Revision,
    pub prev_revision: Revision,
    pub op: OpKind,
    pub actor: Actor,
    pub owner_epoch: OwnerEpoch,
    pub at_ms: i64,
    pub payload_hash: [u8; 32],
}

// ---- 错误 ----
pub enum LedgerError {
    WorkOwnerSuperseded { expected: OwnerEpoch, actual: OwnerEpoch },
    RevisionConflict { expected: Revision, actual: Revision },
    ActiveRunExists { active_run_id: RunId },
    RunTerminal { run_id: RunId },
    BoundaryNotTerminal { run_id: RunId },
    WorkReferenceReadOnly { work_uid: WorkUid },
    CreateDenied { reason: DenyReason },
    ChildLimitExceeded { limit: u32 },
    DepthExceeded { max_depth: u8 },
    JournalGap { from: Revision, missing_to: Revision },
    NeedsManualReconciliation { work_uid: WorkUid },
    MigrationDiverged { expected: [u8; 32], actual: [u8; 32] },
    UnsafeFilesystem { mount: String },
    VersionUnsupported { found: u16, max_supported: u16 },
    MissingRequestId,
}
```

**目录布局**

```
<session_dir>/
  work/
    ledger.json                  # version=3：works{uid→header} + 近期 journal + create_index + segments 清单
    journal/<work_uid>/<from>-<to>.jsonl   # 只追加，带 sha256；只含已提交 revision
    refs/<work_uid>.json
    migration/works-v1.backup.json
  owner.lock
  owner.json
```

> 目标结构仍是**单文档承载全部 header 与近期 journal**（与现状 `kiana.work_records` 对齐），这样 header 变更与 journal 追加天然同事务、单文件 `tmp → fsync → rename` 原子提交。冷 journal 分段是唯一的多文件部分，用「先落 segment、再提交移除它的 header 版本」保证 journal 不领先。按 Work 拆 `header.json` 是写放大的后续优化，需要先引入 commit manifest 保证多文件原子性，并实测「每会话 Work 数 × 每 Work Run 数」；不提前拆。

## 与其他模块的接口

| 模块 | 账本提供 | 对方提供 | 禁止 |
|---|---|---|---|
| `context-compiler` | `WorkHeader`（含 `owner_epoch`、`revision`、`reference_only`、`detached`）、`WorkReference`、`WorkScopeHeader` | 投影策略、预算、裁剪规则 | 直接改 header；在 `detached` 时注入内容；把 zero-run Work 当「无 Work」 |
| `plan-task-graph` | `begin_child_run` / `finish_child_run`、`depth`、`budget`、取消树 | 任务图、并行度决策、重试策略 | 直接写 header 或 `active_run_id` |
| `acceptance-gate` | `DecideAcceptance`（唯一 Accepted/Rejected 入口）、`EvidenceBinding`、criteria hash | 证据校验、Verifier、判定 | 绕过绑定写 Accepted；用迟到结果验收 |
| `recovery-failure` | `journal`、`revision`、`NeedsManualReconciliation`、`FinishRun(recovered)` | 进程存活、恢复策略、终态化决策 | 静默重放 journal；直接改 header |
| `audit-trace` | durable journal、`JournalRecord`、archive manifest | 导出格式、外部存储、SIEM | 写账本；把事件当权威 |
| `kiana-work` CLI（WP24） | 只读 `list/show/check/audit`、`--json` | 退出码 0–6 | 抢 owner lease；创建目录 |
| `kiana-config` | 读取 `max_depth`、`child_limit`、`lease_ms`、`lock_delay`、`retention` | 配置项与默认值 | 在账本里硬编码策略 |

**`<work-context>` 属性扩展（现状只有 workId/status/profile/source）：**

```text
<work-context
  workId="..." workUid="..." status="..." profile="..."
  source="user_data"
  owner="conv_xxx"            <!-- 新增：owner conversation -->
  revision="42"               <!-- 新增：header revision -->
  reference="read_only|detached|owned"  <!-- 新增 -->
  acceptanceStatus="...">
```

只有 `reference=owned` 才允许把该 Work 的约束当作可执行上下文；`read_only` 必须标明来源与 revision；`detached` 不注入。

## Kiana 现状差距与落地切入点

| 现状（locator） | 差距 | 切入点 | 阶段 |
|---|---|---|---|
| `WorkHeader` 无 `revision`、`owner_epoch`、`run_seq`、`dedupe_key`（`work_store.rs:979-1025`） | 无法 CAS、无法 fencing、无法确定性选 tip | 新增字段，文档 `version` 2→3，record schema 1→2；旧二进制 fail-closed | P1 |
| `CreateWork` 只按 `work_id` 查重，无 `request_id`、无 work_uid 全局查重（`:1368-1397`）；`allocate_work_id`（`:2015`）与 `create_work`（`:1705`）两事务；`crates/kiana-session/src/agent_session/work_api.rs:26,52` | 重复创建、孤儿 id | 合并为单事务 `create_work`/`create_and_begin` + dedupe 索引 | P1 |
| `begin_record` 在 active 存在时对任意不同 run_id 返回 `Existing(active)`（`:356`） | 调用方无法区分「我的 Run 已存在」与「别人占着」 | 改为 `ActiveRunExists { active_run_id }` | P1 |
| `tip_run` 按 `finished_at_ms` 最大（`:1075-1090`） | 墙钟跳变选错 tip | 改为 `run_seq` | P1 |
| `finish_record` 无 `expected_revision/epoch`，非 active 的迟到 finish 仍可能把 header 推向 Submitted（`:413-460`） | 迟到结果污染状态 | CAS + `LateResultArchived` | P1 |
| 无 journal，`WorkEventKind` 明确 best-effort 非权威（`work.rs:9`；WP12 `WorkEventSink` 非落盘） | 无 durable 变更历史，无法对账 | 新增 `JournalRecord` + 分段文件 + 三源裁定 | P1 |
| `fork` 只做 fork_copy、复制全部 runs、无边界、无 reference/import（`:1466-1535`） | 伪共享与体积膨胀 | 边界 + `WorkReference` + `detached` + `import` | P2 |
| `ensure_works_migrated` 只写文档内 `legacyBackup`/`{recordCount}`（`:214-255`）；`encode_header` 用 `serde_json::to_value`（`:167-208`） | 无外部备份/hash/时间戳；字节不稳定 | expand/migrate/contract + `kiana-json` + golden fixture | P1 |
| owner 只有 flock，无 epoch（`owner.json`/`owner.lock`） | 僵尸进程可回写 | `owner_epoch` + `ClaimOwner` + `WorkOwnerSuperseded` | P2 |
| `work_context.rs` 的 `<work-context>` 只有 workUid/objective/constraints/acceptance/forkedFrom（`:822-855`）；`WorkScopeHeader` 仅 5 字段（`:458-469`） | 无法标注 owner/reference/revision | 扩展属性与 scope header；`detached` 不注入 | P2 |
| `list_all_sessions` 只返回每个 header 的 tip record（`:1635`） | 丢失 lifecycle 与 skip reason | 新增 `list_all_session_headers`（WP24 要求） | P2 |
| 无 close/archive finalizer、无 GC 策略 | 证据保留与删除冲突 | 两阶段 + finalizers + retention policy | P3 |
| 无创建授权模型 | PM 可静默建长期 Work | `Authorization` 分档 + 审计 | P2 |

**落地路径：**

1. **P1（WP12 扩展）**：在 `crates/kiana-session/src/subagent/` 内新增 `work_ledger/` 模块（`header.rs`、`journal.rs`、`ops.rs`、`lease.rs`），保留 `work_store.rs` 的对外方法名作为薄适配层，先让现有 `work_lifecycle.rs`/`work_api.rs` 无感迁移。这一阶段不动 `WorkRequest`/`WorkResult`（它们仍是执行契约）。
2. **P2（WP24）**：只读 CLI、owner epoch、index 缓存、reference/detached、`<work-context>` 扩展。
3. **P3**：close/archive/GC；迁移 contract；评测。
4. **抽 crate 的条件**：当 `kiana-session` 因账本代码导致编译时间或 `!Send` 边界问题不可接受时，先抽出 `kiana-work-types`（`WorkHeader`/`RunRecord`/`WorkRequest`/`WorkResult`/`ApprovalRef`），再抽 `kiana-work-ledger`。**不先抽 crate 再改语义**——那会把迁移成本翻倍。

## 验证与评测

### A. 确定性测试（可证伪）

| 编号 | 测试 | 通过判据 |
|---|---|---|
| T1 | 同 `request_id` 重复创建 | 第一次 `Created`，第二次 `Existing`，账本字节不变（零写） |
| T2 | 同 `request_id` 不同参数 | `Conflict`，`mismatched` 精确列出字段，零写 |
| T3 | 两进程并发创建同一 request | 一个 `Created` 一个 `Existing`；`work_uid` 唯一；无孤儿 `work_id` |
| T4 | 在 create 与 begin 之间 kill -9 | 重开后要么「Work Open 无 Run」，要么「Work Running 有 Run」，不存在「有 Run 无 header」 |
| T5 | active 存在时用不同 run_id begin | 返回 `ActiveRunExists { active_run_id }`，绝不返回 `Existing` |
| T6 | 5 个 worker child 乱序完成 | `active_run_id` 不变；最终 header 与完成顺序无关（状态机等价） |
| T7 | 审批 A 之后 B 成为 active，再批准 A | 拒绝；A 仍 `AwaitingApproval`；B 不受影响 |
| T8 | finish 非 active 的迟到 Run | 写 `LateResultArchived`；header/tip/acceptance 不变 |
| T9 | 同 `(run_id, terminal_seq)` 重复 finish | 第二次 `NotApplied`，零写 |
| T10 | 把 `finished_at_ms` 人为回拨/前跳 | tip 仍由 `run_seq` 决定 |
| T11 | fork 边界为非终态 | `BoundaryNotTerminal`；源账本字节不变 |
| T12 | fork through 边界 | 恰好复制 N 个 runs；新 uid；无 approval；源被 fork 计数 +1 |
| T13 | 只读引用写入 | `WorkReferenceReadOnly`，零写 |
| T14 | 源删除后引用 | 自动 `detached`；上下文注入跳过；不 panic |
| T15 | import 同 uid 不同 owner | 新 uid + `imported_from`；不覆盖 |
| T16 | v1 fixture 迁移 | golden hash 稳定（连续 3 次、3 个平台一致）；幂等；rollback 后字节 == 迁移前 |
| T17 | 迁移各步骤注入崩溃 | 只能观测到完整 v1 或完整 v2，无半迁移 |
| T18 | 删除某 journal segment | `JournalGap` → `NeedsManualReconciliation`，写冻结 |
| T19 | 旧 epoch 写 | `WorkOwnerSuperseded`，零写；新 epoch 成功 |
| T20 | 有 active run 时 close | 拒绝；引用计数 >0 时 close 停在 closing，不 GC pin 证据 |
| T21 | 零 Run Work | 可创建、可列出、可 begin、可 close；30 天后标 `stale` 但不删除 |
| T22 | `work_id > 2^53` | 字符串化，round-trip 字节一致 |
| T23 | PM 越权创建长期 Work | `CreateDenied`；父 scope 内创建允许；无 dedupe key 的事件创建拒绝 |
| T24 | fsync 失败注入 | 提交失败并报错，不返回成功；重开不出现「写了但没落盘」 |
| T25 | NFS/SMB 挂载 | `UnsafeFilesystem`，只读或拒绝，不进入可写模式 |

**性质测试**：随机生成 op 序列（create/begin/finish/fork/claim/close 与并发交错），在真实 ledger 与一个 200 行的参考状态机上各跑一遍，比较最终 header 的 `(work_uid, revision, run_seq, active_run_id, state, tip_run_id, created_set)`。任何分歧即失败。至少 10,000 个随机序列。

### B. 评测指标（真实任务）

| 指标 | 定义 | 目标 |
|---|---|---|
| 独立验收率 | gate 通过数 / Submitted 数 | 对照组比较，不设绝对目标 |
| 误判完成率 | Submitted 但 gate 拒绝 / Submitted | 越低越好；与单 Agent 比较 |
| 重复 Work 率 | 重复创建 / 总创建（故障注入下） | 0 |
| 身份丢失率 | 无法解析 work_uid 的 Run / 总 Run | 0 |
| 冲突/恢复率 | `CreateConflict` + `NeedsManualReconciliation` 出现后成功收敛的比例 | 100% 可解释 |
| 迁移失败率 / 回滚成功率 | 迁移失败次数 / 回滚后字节一致次数 | 失败 0；回滚 100% 字节一致 |
| token / 耗时 | 全链路 token、wall time | 与单 Agent / PM+单 Worker 对比 |

**A/B 设计**（按用户要求）：同一个 DeepSeek 模型、同一仓库快照、同一验收标准，比较「单 Agent」「PM + 单 Worker」「PM + 按需并行」三组。先跑确定性测试（切换隔离、旧证据不能验收新版本、无关修改不触发重查），再跑真实任务。**不以「PM 上下文短了多少」作为胜出标准。**

**故障注入矩阵**：kill at create/begin/finish；重复投递；时钟跳变；旧 epoch 回写；迟到 commit；journal segment 删除；磁盘满/fsync 失败；网络 FS；并发 fork。

## 未解决风险

| # | 风险 | 影响 | 缓解 / 观测 |
|---|---|---|---|
| R1 | 三源不一致的收敛规则没有直接研究或产品证据 | 事故时可能收敛到错误状态 | 冻结而非自动修复；故障注入覆盖；事故复盘后迭代规则 |
| R2 | 无 owner 服务时，跨机器单写无法保证；离线副本不可检测 | 两台机器可各自认为自己持有同一 uid | 首期只承诺单机多进程；禁止复制 session 目录；跨端走 import/reference |
| R3 | PM 自主创建 Work 的 consent 模型无实证 | 过度打扰或形同虚设 | 先保守（expansion 必问），测打扰率再调 |
| R4 | child 并发 + 审批 + 取消的状态组合爆炸 | 出现难以复现的审批错绑 | 审批绑 `(run_id, attempt, epoch, digest)`；状态机参考实现做等价测试 |
| R5 | 迁移字节稳定与旧二进制 fail-closed 无产品证据 | 回滚失败或静默误读 | golden hash + restore drill + 旧二进制 fixture |
| R6 | 保留期 90/365 天无定量依据 | 过早删证据或磁盘膨胀 | 标 policy，可配置；按实测调整 |
| R7 | 零 Run Work 变僵尸 | 列表被「未开始」淹没 | stale 标记 + 排序；不自动删除 |
| R8 | 所有证据来自通用分布式/durable execution/数据库/coding agent 评测，**没有直接研究 coding agent 持久 Work 账本** | 外部效度弱 | 明确标注为类比；用本地确定性测试与真实 A/B 补足 |
| R9 | `<work-context>` 属性扩展会影响快照测试与模型行为 | 兼容成本与行为漂移 | 新增属性带默认值；先只读双跑，再切换 |
| R10 | journal 与 header（含全部 `RunRecord.request` 快照）的写放大、磁盘占用未实测 | 长会话可能膨胀，每次 finish 重写整个账本文档 | 分段 + 有界近期 journal；profile 每次 finish 写字节数；超过阈值再拆 Run sidecar |
| R11 | 历史数据的 `finished_at_ms` 已被用于 tip，回填 `run_seq` 可能改变既有展示 | 用户看到 tip 变化 | 回填规则写入 migration 记录；提供一次性 diff 报告 |
| R12 | 消费者产品（ChatGPT Work/Grok/dot）无官方机制文档 | 不能作为设计依据 | 标未核实 [52]，只做体验参考 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| [1] | Kiana `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §1（身份）、§2（v2 布局）、§5（转移表）、§7（W1–W6）、§8（迁移）、§11（实现状态） | 已核实 | D1/D2/D5/D6/D7/D8 |
| [2] | Kiana `crates/kiana-session/src/subagent/work_store.rs`：`WORK_RECORD_VERSION` :36；`ensure_works_migrated` :214-255；`begin_record` :310-411（别名 :356）；`finish_record` :413-460；`WorkHeader` :979-1025；`tip_run` :1075-1090；`is_writable_by` :1099-1101；`CreateWork` :1368-1397；`Fork` :1466-1535；`create_work` :1705；`begin_run` :1714；`list_all_sessions` :1635；`allocate_work_id` :2015 | 已核实 | 现状与差距 |
| [3] | Kiana `crates/kiana-session/src/subagent/work.rs:9`（事件非权威）、:146-200（`WorkRequest`）、:379-399（`WorkEvidence`）、:458-490（`WorkResult`）、:627-666（`WorkEventKind`）、:682（`WorkStore` trait） | 已核实 | D2/D3/D5 |
| [4] | Kiana `crates/kiana-session/src/work_context.rs:110-123`（checkpoint）、:232-251（`ScopedProjection`）、:458-469（`WorkScopeHeader`）、:501-600（`resolve_scope`）、:822-855（`<work-context>` 注入） | 已核实 | 接口与差距 |
| [5] | Kiana `crates/kiana-session/src/agent_session/startup_recovery.rs:203-360`（`recover_work`、`outcome_unknown`、`NeedsManualReconciliation`） | 已核实 | D2/D5 |
| [6] | Kiana `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md`（WorkId 稳定、work_uid 规范身份、fork_copy 默认、RunId 每次唯一、零 Run 创建、审批同 Run） | 已核实 | D1/D5/D7 |
| [7] | Kiana `Kiana_Work_设计想法总览.md`（用户方向、历史规格、评测建议） | 已核实 | 全篇 |
| [8] | Kiana `Kiana_Work_对话记录.md`（V1.1 裁决、10 个问题；本次读 620-739 段） | 已核实 | D5/D6/D7 |
| [9] | `/tmp/kplan/plan/00-MASTER-PLAN.md`、`WP12-work-multiagent.md`、`WP24-work-productization.md`（WorkEventSink 非落盘、只读 CLI、exit 3、`list_all_session_headers`） | 已核实 | 现状与落地 |
| [10] | Temporal docs：WorkflowIdReusePolicy（`AllowDuplicate`/`AllowDuplicateFailedOnly`/`RejectDuplicate`/`TerminateIfRunning`）；WorkflowIdConflictPolicy 默认 `Fail`，`UseExisting` 返回现有 open execution 的 Run Id | **修正**：此前只记三个复用值；「只在旧执行关闭后才复用」不成立 | 对比表/D1 |
| [11] | Temporal docs：Child Workflows / Parent Close Policy（`Terminate` 默认、`RequestCancel`、`Abandon`）；父 Continue-As-New 不携带 child；建议单父 ≤1,000 child | 已核实 | D3 |
| [12] | Temporal docs：Continue-As-New（同 WorkflowId 新 Execution，Execution Chain） | **修正**：「调用方仍视为同一个 Workflow Execution」无依据 | 反面证据/D1 |
| [13] | Restate `crates/types/src/identifiers.rs:655-710`（确定性 `InvocationId`）；`crates/ingress-http/src/handler/error.rs:99-102`；`crates/ingress-http/src/handler/service_handler.rs:184-189`（冲突返回已有调用） | 已核实 | 对比表/D1 |
| [14] | A2A `docs/topics/life-of-a-task.md:16-30,77-84`；`specification/a2a.proto:186-208`（状态集合）；artifact 版本 `:117-128` | 已核实 | 对比表/D5/D7 |
| [15] | DBOS `_enqueue_options.py:45-58`（dedupe 默认 reject；return-existing 丢弃参数；`DBOSWorkflowIDInUseError`）；DBOS docs 持久化措辞 | **修正**：原文是「workflow input 与 step output 都持久化」，不是每个 step 的输入/输出；「大对象只存引用」是建议 | 对比表/D1 |
| [16] | Claude Code `src/bridge/codeSessionApi.ts:84-90`（每次 `/bridge` 递增 `worker_epoch`） | 已核实 | 对比表/D6 |
| [17] | Codex `app-server-protocol/src/protocol/v2/thread.rs:577-640`（`last_turn_id` 含、`before_turn_id` 不含、in-progress 不可引用、ephemeral/persisted、`attach_to_source`） | 已核实 | 对比表/D7 |
| [18] | opencode `packages/core/src/session.ts:300-360`（`input.id ?? new ID`；`SessionAlreadyProjected` 后返回现有身份） | 已核实 | 对比表/D1 |
| [19] | Kubernetes docs：finalizers；ownerReferences（跨 namespace 视为不存在）；resourceVersion（客户端有责任携带） | 已核实；**修正**：原文是「有责任」而非严格 must | 对比表/D9/D7 |
| [20] | Git worktree man page | **修正**：`-d` 只是 detach HEAD；页面无「一次性」字样；objects 共享未显式点出 | 对比表/D7 |
| [21] | GitHub Actions docs：`run_attempt` 从 1 开始 | 已核实 | 对比表/D3 |
| [22] | Chubby（Burrows, OSDI 2006）：lock-delay 上限 1 分钟 | 已核实 | D6 |
| [23] | ZooKeeper（Hunt et al.） | **修正**：venue 是 USENIX ATC 2010，不是 SOSP 2010；写读成本约 50x 只在 13 服务器成立（460k/8k≈57.5x），3 服务器 87k/21k≈4.1x | 对比表 |
| [24] | Lamport, “Time, Clocks, and the Ordering of Events in a Distributed System”, CACM 21(7), 1978 | 已核实 | D4 |
| [25] | Kleppmann, *Designing Data-Intensive Applications*：fencing token 单调、存储端拒绝旧 token | 已核实 | D4/D6 |
| [26] | GitHub 2018-10-21 incident report | **修正**：事发时 fail-forward；2018-10-22 16:24 UTC 副本同步后成功 failover 回原拓扑；954 条未复制写是一个繁忙集群；降级 24h11m；分区 43s；约 200k webhook 因 TTL 丢弃 | D6 |
| [27] | GitLab 2017-01-31 postmortem | 已核实：四种恢复手段三种不可用；约 6h 快照；约 18h 停机；约 5000 projects / 5000 comments / 700 users | D8/D9 |
| [28] | Linux `flock(2)` man page | **修正**：独立 open fd 互不影响，但同进程锁可能互相阻塞；NFS 2.6.12+ 用 fcntl 模拟；SMB 5.5+ 用字节范围锁且 mandatory；无跨文件系统保证 | D6 |
| [29] | Stripe idempotency keys docs（v1 语义） | 已核实：key ≤255 字符；至少保留 24h；同 key 并发冲突不保存结果；参数不一致报错 | D1 |
| [30] | Tyler Treat, “You Cannot Have Exactly-Once Delivery” | **修正**：日期 2015-03-25，不是 n.d. | D4 |
| [31] | “Files are hard”（2015-12-13）；fsyncgate；Gunawi et al., FAST '08 | **修正**：JFS 24.4%/ext3 22.1% 是「忽略错误码比例」，不是磁盘故障率；5–20% 磁盘两年至少一次错误、0.5%/年静默损坏；PostgreSQL 12 起 fsync 失败直接 PANIC | D2/D8 |
| [32] | Martin Fowler, “Parallel Change”, 2014-05-13 | **修正**：原文「不 contract 会更糟」用的是 *might* | D8 |
| [33] | F1（Rae et al., SIGMOD 2013） | 已核实：10–20 分钟指「不涉及 reorganization」的典型变更 | D8 |
| [34] | Coda（CMU 分布式文件系统） | 已核实（仅机制）：storeid 是「最后一次更新」而非「最后更新者」；「交给人工」是 manual repair 的设计讨论 | D2/D9 |
| [35] | Beldi（USENIX ATC 2020） | 已核实：用 instance id 取代 intent id；约 1,823 行 Go | D1 |
| [36] | Magentic-One | **修正**：GAIA 38.00±5.5 与 AssistantBench 27.7±6.5 是 GPT-4o+o1；WebArena 32.8±3.2 是 GPT-4o，不是同一配置；persistent-inefficient-actions 最常见，insufficient-verification-steps 次常见；stall 阈值 ≤2 | 反面证据 |
| [37] | “Scaling Agent Systems”（arXiv:2512.08296v3） | 已核实：+80.8% 到 −70.0%，R²=0.373（调整后 0.413），260 配置 / 6 benchmark / 3 LLM family / 5 架构 | D3/评测 |
| [38] | MAST（Multi-Agent System Failure Taxonomy，2025） | 已核实：1600+ traces、7 框架、14 failure modes、3 类；150 traces κ=0.88 | D3 |
| [39] | AgentRewind | 已核实：87.8/94.3 仅 GPT-5.4 + mini-SWE-agent；MettleBench 82 任务来自 5 benchmark；恢复 8.0%→30.0%；trace 50.5–337.2 | 评测 |
| [40] | Anthropic, “How we built our multi-agent research system” | 已核实：内部研究评测 90.2% 提升；约 15x chat token（单 agent 约 4x）；编码并行收益少；subagent 同步、lead 不能 steer | D3/反面证据 |
| [41] | Cognition, “Don't Build Multi-Agents” | 已核实：context fragmentation、conflicting implicit decisions；默认单线程 + compression；子 agent 拿完整 trace | D3/D6 |
| [42] | Agentless | 已核实：SWE-bench Lite 32.00%、96 fixes、$0.70 | 支持证据 |
| [43] | Concord（arXiv:2610.05281v1） | 已核实：46.4% fewer tokens；40/40 recover count；工具观察在文件改变后需更新 | 支持证据 |
| [44] | “The Complexity Trap”（arXiv:2508.21433） | 已核实：masking 成本减半，solve rate 持平或略高；hybrid −7%/−11% | 支持/反面 |
| [45] | LFS（Rosenblum & Ousterhout, TOCS 1992） | 已核实：65–75% 带宽；唯一明显例外是「随机写后顺序读」 | D2 |
| [46] | Progent | **修正**：v3 标题《Progent: Securing AI Agents with Privilege Control》/2026；39.9→1.0、70.3→3.9 是 v3 数字；monotonic confinement 仅 v3 有 | 反面证据（未直接用于决策） |
| [47] | OWASP LLM06（Excessive Agency）；EchoLeak（CVE-2025-32711，arXiv:2509.10540，2025-09-06，Pavan Reddy & Aditya Sanjay Gujral） | **修正**：OWASP 页面没有「限制 agent/tool 创建」的建议，最接近的是避免 open-ended extensions / 限制 LLM extension 功能；EchoLeak 属实 | D10 |
| [48] | CNIL（2018-09，10 页） | 已核实：commitment/密钥销毁/密文使数据「practically inaccessible」，不等于完全合规 | D9/D10 |
| [49] | Confluent, “Dual-Write” | **修正**：作者 Wade Waldron，2024-05-29，不是 Gunnar Morling；「ghost event」/「at-least-once」不是原文用词 | D2（旁证） |
| [50] | DBOS CIDR 2026 论文 | 已核实：PDF ACM Reference 标 2025，会议为 2026-01-18~21 | 对比表 |
| [51] | Chronos（BAAI 页面摘要） | 已核实（**仅摘要**，未打开 PDF）：16.7x 与 5 种存储为摘要所述 | 未用于决策 |
| [52] | ChatGPT Work / Grok / dot 的 Work 机制 | **未核实**：无官方机制文档，仅界面观察；不作为任何决策依据 | 附录 |
| [53] | 三源（header/journal/session file）不一致收敛的直接研究 | **未核实**：未找到直接研究；本文标为设计判断 | 附录 |

**未核实来源的处理**：[52][53] 只出现在风险与附录中，不支撑任何决策；[51] 仅摘要，未用于决策。其余标「修正」的条目，正文一律采用**修正后**的表述，未采用修正前原文。
