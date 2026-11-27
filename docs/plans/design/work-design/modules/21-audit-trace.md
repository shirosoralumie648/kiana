# 21 事件流、可观测与审计导出（Audit & Trace）

> 定位：Work 模式下的「证据层」。它回答的不是「模型说了什么」，而是「谁在哪个版本上、依据哪份证据、做了什么决定，系统是否如实记下了这件事」。审计账本与诊断遥测分层：账本是穷尽、不可改写、可校验的；遥测是可采样、可丢弃、只用于诊断的。
>
> 本文是设计拍板，不是实现完成报告。`[R#]` 指向文末参考文献；`已核实` 指本会话读过源码、文档或论文；`修正` 指核查推翻了原始口径，正文只使用修正后的内容；`未核实` 只出现在附录 A，不支撑任何决策。
>
> 范围：append-only 事件记录与 schema 版本、跨 Agent/进程 trace 关联、时间线、成本与延迟归因、审计查询、确定性审计包导出、决策可追溯、恢复对账与评测复用所需的 replay、隐私脱敏与保留。明确不做：改写原始会话 JSONL、业务语义判定、界面呈现、恢复执行本身。

## 职责与边界

### 负责

| 能力 | 本模块的具体职责 | 交付物 |
|---|---|---|
| 审计事件账本 | 定义事件分类、事件身份、写入语义、分段与封口；保证 C0 事件与业务操作同事务 | `AuditEvent`、`AuditLedger`、`SegmentManifest` |
| schema 版本 | 事件与审计包的版本化、writer/reader 兼容、未知事件保留与显式升级 | `EventSchema`、`upcast`、`UnknownEvent` |
| 跨 Agent/进程 trace | 传播 W3C trace 上下文，绑定权威 Work/Run/Agent/Task ID；trace 只做关联 | `TraceLink`、`AuditTimeline` |
| 时间线与查询 | 按 Work/Run/Agent/事件类/时间查询；keyset 分页；查询自身可审计 | `AuditQuery`、`AuditPage`、`AuditCursor` |
| 成本与延迟归因 | 每次模型调用的 token/缓存/重试/价格版本记账；区分 recorded/unreported/partial | `UsageRecord`、`PriceBookRef`、`CostRollup` |
| 决策可追溯 | 决策时刻记录 actor、上下文版本、证据引用、判定者类型与独立性 | `DecisionRecord`、`ContextBinding` |
| 审计包导出 | schema 级 canonical form、路径归一化、稳定排序、逐字节可复现、原子写 | `WorkAuditBundleV1`、`AuditArchiveV2` |
| 完整性与防篡改 | 段内哈希链、段间链、checkpoint/Merkle、空段证明、外部锚；签名单独版本化 | `SegmentDigest`、`Checkpoint`、`VerifyReport` |
| 恢复对账与 replay | 三源对账、UNKNOWN 隔离、投影 replay 与受限执行 replay；不重跑模型 | `ReconciliationReport`、`ReplayPlan` |
| 隐私与保留 | 写入前脱敏、捕获默认关闭、按 Work/主体加密粉碎、tombstone、legal hold | `RetentionPolicy`、`Tombstone` |
| 自观察 | `audit verify/status`、gap 计数、链断裂定位、backfill、每日校验 | `AuditStatus`、`AuditGap` |

### 不负责（明确交出去）

| 事项 | 归属 | 本模块的边界 |
|---|---|---|
| 原始会话 JSONL 的写入、迁移、重写 | session 持久化 / 02 账本 | 只读扫描；绝不删除、改写、重排既有条目 |
| Work/Run 状态机、header、revision、owner epoch | work-ledger（02） | header 是唯一状态权威；审计只消费同事务 journal 与事件 |
| 审批 TTL、收件箱、通知 | human-attention（04） / approval-center（19） | 记录审批事实；不自动裁决、不代替审批状态机 |
| 验收判定 | acceptance-gate（16） | 记录判定与证据引用；不判定通过 |
| 证据载荷、证据 GC、证据导出 | receipt-evidence（15） | 引用 evidence id/version/digest；记录读取；不复制载荷 |
| 预算控制 | budget-governor（11） | 记录 usage 与价格；不做预算裁决 |
| 恢复执行、重试策略 | recovery-failure（20） | 记录恢复事件与 UNKNOWN；不执行恢复 |
| 评测打分、基准运行 | eval-and-gates（22） | 提供时间线、哈希与 replay case；不定义评分 |
| 权限裁决 | permission engine / trust-boundary（18） | 记录 access 与策略结果；不重新裁决 |
| UI 呈现 | conversation-focus / TUI / desktop | 只提供查询 API；不定义布局与交互 |
| 网络传输、SIEM 投递 | 部署层 | 只产出可导出的包与校验器 |

### 三条硬规则

1. **只追加，不改写。** 审计事件一旦封口不可修改、不可删除；原始会话 JSONL、`kiana.work_records`、证据文件都不因审计而被重写。删除只发生在保留策略允许的载荷上，并以 tombstone 事件留下事实。
2. **审计不是第二状态权威。** Work/Run 状态只由 02 的 header CAS 写；审计事件不能反过来重建或覆盖状态。事件缺失时报告 gap，不猜测状态。
3. **「没记录」不等于「没发生」。** 任何丢失、截断、未知事件、未知顺序都显式写入 `AuditGap` / `truncated` / `unknownKinds`；导出包宁可在完整性上标 degraded（exit 2），也不伪装成干净的完整包。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

> 模块定义把本模块标为 `origin=user-extended`。但《Kiana_Work_设计想法总览》里，用户直接说的是「独立证据」「真实入口」「查支持与反例」「事实版本化」「对话体验不变」等方向；**审计包信封、哈希链、保留矩阵、成本账本、replay 模式**都是调研或工程计划新增的，不冒充用户原话。WP24 的 `kiana work audit` 属于工程计划（历史规格/工程建议），不是用户直接提出的功能。

| 编号 | 想法 | 来源与性质 | 本模块如何落实 |
|---|---|---|---|
| I1 | 用户体感仍然是一个对话；Work 在背后组织执行 | 用户方向（总览 §1） | 审计不进入对话主路径；TUI/CLI 只读查询，失败不阻塞对话 |
| I2 | 不能拿 Worker 自报代替独立证据；提交不等于接受 | 用户原话/历史规格（总览 §1、§4） | 决策记录绑定 evidence 引用与 verifier 类型；self-attested 单独标注（D6） |
| I3 | 设计问题要查相关工作，既查支持证据也查反例 | 用户原话（总览 §2 第 5 条、§6） | 本文「研究证据」分支持/反面；反面证据直接改变设计（D10、D13） |
| I4 | 通过版本控制等方式让事实又准又快 | 用户方向（总览 §1） | evidence ref 带 version/digest；context revision 绑定，不复制正文（D6、D12） |
| I5 | 旧 Run 晚到只作历史保存，不覆盖当前状态 | 历史规格（总览 §4，非用户直接引语） | 账本 append-only；迟到事件按 event_id 去重并保留，不覆盖 |
| I6 | 不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用 | 用户原话（总览 §1） | 验收要求真实 CLI/TUI/CI 入口与可证伪测试，不以文档代替（§9） |
| I7 | 关注 Codex、Claude Code 等产品的完整度、交互和配置 | 用户方向（总览 §1） | 对比表覆盖 Langfuse/CloudTrail/Claude Code/Codex/deer-flow 等，且标出不适用处 |
| N1 | 确定性审计包，`bundleVersion:1` 信封，`sha256(payload)==digest` | 调研/工程计划新增（WP24） | D9；P0 直接实现，不改既有格式 |
| N2 | 分段哈希链、checkpoint、空段证明、外部锚 | 调研新增（CloudTrail/CT/Crosby） | D10；明确「可检测篡改，不证明未漏记」 |
| N3 | 按事件类分级 fail-open / fail-closed | 调研新增（Langfuse/K8s/open-swe/deer-flow） | D11；C0/C1/C2 注册表 |
| N4 | 每次 API 调用的成本/缓存/重试归因 | 调研新增（Claude Code/Anthropic/AWS） | D8；per-attempt usage ledger |
| N5 | W3C traceparent/tracestate 跨 Agent 关联 | 调研新增（W3C/Dapper/Pivot） | D7；trace 只做关联，不做身份与排序 |
| N6 | 投影 replay 与受限执行 replay | 调研新增（DBOS/Thinking Machines/τ-bench） | D13；不重跑模型、不改 live 状态 |
| N7 | 保留矩阵、加密粉碎、tombstone | 调研新增（EPRS/OpenAI 事故/15 模块） | D12；原始 JSONL 永不因保留而改写 |
| N8 | 事件 schema 注册表与未知事件保留 | 调研新增（Kleppmann/RFC 9413/open-swe） | D4/D5；未知事件保留原始字节与摘要 |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Langfuse [R1][R2][R3][R4] | Postgres 行为事实源，ClickHouse 审计投影；变更审计 fail-open + savepoint 隔离，读取审计 fail-closed；确定性事件 id；ReplacingMergeTree 去重；`(timestamp,id)` keyset；字段按 2048/512 字节截断但绝不丢事件；actor 按事件时刻快照 | 按事件类声明失败语义；确定性 id；keyset；截断不丢事件；actor 快照 | 其审计是产品操作审计（org/project/resource），不是 Work/Agent 决策账本；保留期不可配置且项目保留策略不适用，Kiana 需要自己的保留矩阵；依赖 ClickHouse 的 ReplacingMergeTree，Kiana 单机不引入 |
| AWS CloudTrail [R5][R6] | 每小时 digest 文件，`logFiles[]` + `previousDigest` 五字段链；空 `logFiles` 断言该小时无日志；`_backfill` 补发；SHA256withRSA 签名；关闭校验一小时后断链；每 Region 独立密钥 | 空段证明；previous 链；补发标记；签名与密钥轮换；保证边界写清楚 | 云服务多租户、S3 对象与 Region 密钥模型；本地单用户没有同等 KMS；它只能发现改/删/伪造，不能证明封口前没漏记 |
| Claude Code OTel [R7][R8] | 每次 API 请求后记 cost/token；`query_source` 分 main/subagent/auxiliary/plugin；cacheRead/cacheCreation 单列；`prompt.id` 串一次用户提示；`event.sequence` 按进程计数；采样可远程配置、失败批次落盘重试 | 按来源归因；缓存分列；per-process sequence；失败批次重试 | 采样与审计穷尽性冲突；`request_id` 只在部分事件出现，`client_request_id` 只在第一方 API 的 api_request/api_error；不能把遥测事件当审计账本 |
| Linear Agent Activity [R9] | thought/elicitation/action/response/error 五类；服务端校验形状；ephemeral 仅限 thought/action；六种会话状态由最近活动推导 | 类型化事件；服务端校验；派生状态与事实分离 | 它是交互协议，不是持久审计；ephemeral 活动不可用于事后取证；状态由最近活动推导不适合作为 Work 权威 |
| Mastra [R10][R11] | append-only 审计域；动作命名空间；`recordOnce` idempotencyKey；元数据 4096 截断为 `{truncated:true}` 绝不丢事件；默认 50/最大 200，`(time,id)` 游标；`record()` fail-open 返回 null；run-audit 30s stale；usage 2400 JSON 预算、`{status:'unreported'}` | 动作目录；幂等键；截断不丢事件；keyset；usage 三态 | 审计域 fail-open 会静默丢失；30s 心跳把「进程还在但卡住」误判为 stale；JSON 预算会截断步骤细节 |
| open-swe [R12][R13][R41] | 审计中间件只记写方法、逐端点 opt-in、从不记 payload；3s `fail_after(shield=True)` 吞掉失败；`on_conflict_do_nothing`；keyset `(request_time,id)`；写入 `extra=forbid`、读取 `extra=ignore` | 不记 payload；逐端点 opt-in；严格写/宽容读；幂等插入 | 吞掉审计失败使调用方无法知道未落盘；`(request_time,id)` 按墙钟分页会漏页/重页；只记写方法会漏读取审计 |
| inspect_ai [R14] | `version` 第一字段、字段顺序即格式；status started/success/cancelled/error；`log_updates` 只追加；`.eval` zip 可只追加 header；`if_match_etag` 条件写；可从样本缓冲恢复 | 版本在前；字段顺序稳定；追加式更新；条件写 | 评测日志不是审计账本；zip 追加依赖文件格式；没有跨 Work 查询与保留策略 |
| DBOS [R15] | `workflow_status` + `operation_outputs`（PK `workflow_uuid,function_id`）+ `workflow_events` 收件箱；重放读已记录输出；rewind 仅终态 | 步骤输出表；重放读记录；终态才 rewind | 它重放的是工作流编排，不是模型决策；不解决审计完整性与导出 |
| Codex [R16] | JSONL 是权威；SQLite 是派生索引，启动回填门 1s/30s；`pending_items` + 未写后缀重试；`sync_data` + fsync 目录；64KB 截断；`.pending` 迁移交接 | 权威格式与派生索引分离；写失败保留后缀；截断标记 | JSONL 本身无哈希链/签名；SQLite 索引不可作为审计证据；截断会丢细节 |
| deer-flow [R17][R18] | 写入结果 UNKNOWN 隔离、绝不重放；producer 只信 host 记录；authority 带 run_incarnation/producer_epoch/owner_worker_id/retention_revision；seal receipt 带 `upper_event_seq`；JSONL seq 进程内、按物理换行、保留未终止尾部 | UNKNOWN 隔离；host-only 权威；封口回执；物理读取边界 | 单进程 JSONL 没有跨设备顺序；seq 进程内不能直接当全局顺序；没有查询/导出格式 |
| OTel / Dapper [R25][R43][R44] | span 树、跨 RPC 传播、采样；1/1 采样延迟 +16.3%，1/16 +2.12%，1/1024 −0.20%；span 426B，daemon ≤0.3% 核；采样是代表性子集，head 采样不能保证错误 trace 被采 | span 关联；W3C 传播；采样预算；开销数据 | 采样 trace 不是审计；head 采样会漏；tail sampling 需要数十到数百节点；trace 可丢可伪造 |
| Kubernetes audit [R45] | webhook 默认 batch 异步；buffer 10000 溢出丢事件；throttle qps 10/burst 15；blocking 阻塞 API；blocking-strict 在 RequestReceived 失败即拒请求；无 policy 不记事件 | 分级 blocking；丢事件计数；策略文件 | 默认异步会丢；全局 blocking 会拖垮 API；Kiana 需要按事件类而不是按后端统一 |
| CT / Crosby [R35][R36] | 只增 Merkle 树；叶 0x00、内部 0x01、32 字节 root；SCT/STH、inclusion/consistency proof；hash chain 需要持续审计与至少一个不可腐蚀 auditor；CT 本身不阻止误签发 | Merkle checkpoint；inclusion/consistency；外部 auditor | 需要 monitor/gossip 才完整；单机没有独立 auditor；树规模与证明维护成本高 |
| in-toto / SLSA / reproducible builds [R33][R34][R52] | 每步 functionary 签 link metadata，记录 materials/products/byproducts；SLSA provenance 记 subject、buildType、external/internal parameters、resolvedDependencies、builder.id、invocationId、时间、byproducts；可复现构建给定相同源码/环境/指令产出逐位一致 | 记录 materials/products/byproducts；把「被验收的产物」与「构建输入」绑定；规范 canonical 输入 | in-toto 的 83%–100% 是覆盖历史供应链攻击的比例，不是检测率；可复现构建要求环境一致，Kiana 的模型调用不可复现；签名依赖密钥管理 |
| Spanner / W3C [R27][R48] | TrueTime 把时钟不确定性 ε 显式化（生产 1–7ms，平均 4ms，poll 30s，漂移 200µs/s），commit-wait 后才给外部一致时间戳；traceparent 无认证、可伪造、中间层可改写 | 不把墙钟当全序；trace 只做关联；需要等待/锚定时显式标注 | Kiana 没有 TrueTime；跨设备无法 commit-wait；traceparent 不能做事件身份或排序 |

**横向结论**：所有成熟实现都把「事实源」「派生索引」「诊断遥测」分开；审计写入的失败语义必须按事件类声明；事件 id 与分页要确定性/keyset；导出要有 schema 级规范形式；哈希链只有配合持续审计和外部锚才有意义。没有一家把采样 trace 当审计账本，也没有一家用事件溯源重建业务状态。

## 研究证据（支持 / 反面，分开列）

### 支持

- **采样 trace 的开销是真实的，但审计不能靠采样。** Dapper 在生产搜索集群逐请求测量：1/1 采样平均延迟 +16.3%，1/2 +9.40%，1/4 +6.38%，1/8 +4.12%，1/16 +2.12%，1/1024 −0.20%；span 平均 426 字节，daemon 最多单核 0.3%，采集流量低于网络总量 0.01%。论文结论是「要避免明显延迟退化，采样是必要的」，生产最终用 1/1024 起步再自适应。[R25][R43]
- **细粒度因果监控的常驻开销可以很低。** Pivot Tracing 的 Rename 在 pivot-enabled 行为 0.2%（原始调研的 0.6% 是 Baggage–1 Tuple 的 Create 列，已修正）；137 B 是每请求携带 4 个 tuple 的字节数（约 34 B/tuple），不是每 tuple。[R26]
- **eBPF 级观测有可接受的平均开销，但不是零。** AgentSight 的 userspace daemon 约 6000 行 Rust/C，另有 3000 行 TypeScript 前端；三个工作流平均 2.9%（Understand Repo 3.4%、Code Writing 4.9%、Repo Compilation 0.4%），两项超过 3%；未发现第三方独立复现。[R40]
- **append-only 日志可以用 Merkle 结构证明 inclusion 与 consistency。** CT 用叶 0x00、内部 0x01 的域分离生成 32 字节 root；SCT 是纳入承诺，STH 是签名树头，audit path 证明 inclusion，consistency proof 证明只增。[R36]
- **但 hash chain 必须被审计。** Crosby & Wallach 明确写「Tamper-evidence requires auditing. If the log is never examined, then tampering cannot be detected.」，并假设至少一个 auditor 不可腐蚀；CT 本身不阻止误签发，检测依赖 domain owners/monitor 检查新条目、比对 STH、验证 consistency proof，split view 需要 gossip 或比较才能发现。[R35][R36]
- **分段 digest + 空段证明是可操作的工程形态。** CloudTrail 每小时生成 digest，`logFiles[]` 为空数组时可断言该小时没有日志交付；`previousDigest` 五字段成链，起始 digest 五字段为 null；补发文件带 `_backfill` 后缀和 backfill-generation-timestamp；签名 SHA256withRSA，按 Region 取公钥。[R5]
- **schema 演进有成熟规则。** Protobuf/Thrift 靠稳定 tag 跳过未知字段；Avro 靠 writer/reader schema、默认值和 alias；字段名重命名和 tag 复用会破坏旧 reader。[R24]
- **canonical JSON 只解决表示层。** RFC 8785 规定键按 UTF-16 code units 递归排序、数组保序、IEEE-754 数字、禁止重复键与 NaN/Infinity，但明确不处理时间戳、不做 Unicode normalization、不定义 schema/类型语义；签名属性要在验证前移除。[R53]
- **可复现构建把「产物」与「输入」绑定。** 给定相同 source code、build environment、build instructions，任何一方都应产出 bit-by-bit identical 的指定 artifacts；验证靠逐位比较或加密 hash（「通常」用 hash，不是强制）。SLSA provenance 记录 subject、buildType、external/internal parameters、resolvedDependencies、builder.id、invocationId、startedOn/finishedOn、byproducts，Build L3 要求 externalParameters 完整。[R34][R52]
- **in-toto 的步骤链能覆盖大多数历史供应链攻击。** 每一步 functionary 对 link metadata 签名，记录 materials/products/byproducts，layout 串起步骤；论文在 30 起攻击上报告可覆盖约 83%–100%（这是覆盖比例，不是检测率，已修正）。[R33]
- **成本不能只看 token。** Anthropic 缓存写入 5 分钟 TTL 是 base input 的 1.25 倍、1 小时是 2 倍，cache read 是 0.1 倍；usage 的 input_tokens 只含最后一个 cache breakpoint 之后的 token，total = input + cache_creation + cache_read，默认 TTL 5 分钟。AWS 指出五层调用链每层 3 次重试会让数据库负载放大 243 倍。[R55]
- **模型调用不可复现。** 对 Qwen3-235B 做 1000 次 temperature 0、每次 1000 token 的 greedy 采样，得到 80 种 completion，最常见 78 次；前 102 token 相同，第 103 token 开始分叉；batch-invariant kernel 后 1000/1000 一致，但 Qwen-3-8B 1000 请求从默认 26s 变为未优化确定性 55s、改进 attention 后 42s。[R49]
- **单次成功不是可靠性证据。** τ-bench 的 pass^k 衡量同一任务 k 次全部成功；gpt-4o 的任务成功率 <50%，retail 域 pass^8 <25%。[R39]
- **失败模式与可观测性已有分类。** MAST 从 1600+ 轨迹归纳 14 种失败模式、3 类（规格、协调、验证）；AgentOps 把 LLM Agent 可观测性分为指标、日志、追踪，并强调跨 Agent 关联。两者支持「审计事件类型必须覆盖失败与协调，而不只是成功路径」。[R28][R31]
- **自动化失败归因和 LLM judge 都还不够可靠。** 失败归因最佳方法仅 53.5% Agent 级、14.2% 步级；TRAIL 最佳模型仅 11%。AgentRewardBench 的 1302 条轨迹/3906 条标注上，最佳 judge 精度 69.8%（约 30% 假阳性）；MT-Bench/Chatbot Arena 记录 position/verbosity/self-enhancement 偏差，GPT-4 与人类偏好一致性 >80% 但仍意味着相当比例不同。[R29][R30][R38][R51]
- **没有外部反馈的自我纠错会失败。** Huang et al. 的 intrinsic self-correction 结论是 LLM 无外部反馈时难以自我纠错，性能有时反而下降；Kiana SEC-01 自述审批快照字段批准后重算必然相等、SubagentTurn 是 push 后立即 verify 的自签自验。[R50][R21]
- **陈旧证据会主动误导。** Concord 用源版本追踪陈旧观察，匹配 oracle 恢复且比最强非 oracle baseline 少 46.4% token；stale retrieval 诊断中，只用陈旧仓库片段使 Qwen2.5-Coder-7B 15/17、gpt-4.1-mini 13/17 样本引用过时 helper，相比只用当前片段分别增加 88.2 和 76.5 个百分点；TVCache 只有完整历史工具调用序列匹配才复用，最多 70% 命中、中位快 6.9 倍且不降 reward。[R57]
- **多 Agent 收益高度依赖任务结构与中央验证。** 260 个配置、6 个 benchmark、5 种架构、3 个 LLM family 上，多 Agent 相对单 Agent 从 +80.8%（可分解金融推理）到 −70.0%（顺序规划）；tool-heavy 任务承担协调开销，缺少 central verification 的架构更容易传播错误。[R58]
- **省 token 不等于更快或更便宜。** 近 35,000 次 agent 运行中，使用约三分之一 token 的上下文压缩策略在 Terminal-Bench（Qwen）上反而慢 20–80%。[R59]
- **开放实现的失败语义可直接借鉴。** Langfuse 变更审计 fail-open + savepoint 隔离、读取审计 fail-closed；deer-flow 只在能证明整批都没落库时抛 `RunEventStoreNotCommittedError`，其他异常一律 UNKNOWN 隔离、绝不重放；Codex 以 JSONL 为权威、SQLite 为可重建派生索引；Mastra 元数据 4096 截断但绝不丢事件；open-swe 从不记 payload。[R1][R17][R16][R10][R12]

### 反面 / 限制

- **采样与穷尽性天然冲突。** OTel 明确把采样定位为「代表性子集」，1% 或更低也能「very accurately represent」其余数据；head sampling 不能看完整 trace，因此不能保证包含错误的 trace 被采样；tail sampling 能按 error 采，但组件要有状态、存大量数据，可能需要数十到数百个计算节点。Claude Code 遥测的采样可远程配置、失败批次落盘重试，这与审计账本要求的「不采样、不丢」直接冲突。[R44][R8]
- **异步审计会丢事件。** Kubernetes webhook 默认 batch 异步，buffer 10000 溢出即丢；throttle 默认 qps 10/burst 15；未配置 policy 则完全不记；blocking 会阻塞 API 响应，blocking-strict 在 RequestReceived 阶段失败会让整个请求失败。open-swe 用 3 秒 `fail_after(shield=True)` 吞掉审计写入失败，调用方无法知道没落盘。[R45]
- **fail-open 的审计写入会制造「审计完整」的假象。** Langfuse 的 `stageChangeEvent` 注释明确「Postgres 行仍是事实来源，因此这里失败只记录日志并计数」，失败时 `recordIncrement` + `logger.error`，不抛给调用方；Mastra `record()` 捕获所有异常只 warn 并返回 null。对可重建的派生事件可以接受，对审批/验收/敏感读取则不可接受。[R1][R10]
- **墙钟与 trace_id 不能给跨进程事件排序或做身份。** W3C traceparent 没有认证、签名或完整性，调用方提供且中间层可改写；文档明确攻击者可以伪造 trace-id 冲突使监控数据不可用，或放大 tracing 开销；sampled flag 只是建议。Spanner 必须把 ε 显式化为 1–7ms（平均 4ms）、poll 30s、漂移 200µs/s，并在 commit-wait 后才给外部一致时间戳。open-swe 用 `(request_time,id)` 按墙钟分页，迟到事件或时钟偏差会漏页/重页。[R27][R48]
- **事件溯源会带来重放慢、外部副作用和代码版本问题。** Fowler 明确列代价：重建状态要重放事件，事件多时很慢；重放时外部系统分不清真实处理与 replay；修 bug 后要区分有 bug/无 bug 的历史，可能引入 bi-temporal 行为；结论是「don't go down this path unless you really need to」。[R47]
- **CloudTrail 的保证边界有限。** 它能发现 modify/delete/forge，但关闭完整性校验后「the chain of digest files is broken after one hour」；交付故障后补发的 digest 可能乱序到达，链会暂时看起来是断的；它不能证明封口前没漏记。[R6]
- **hash chain 不是防篡改的充分条件。** 没有审计的 hash chain 只提供事后可验证，不能防止重写；Crosby 假设至少一个 auditor 不可腐蚀；CT 的 split view 需要 gossip 或比较才能发现。[R35][R36]
- **JCS 不能保证业务语义稳定。** RFC 8785 只保证同一份 JSON 值的字节稳定，不处理时间戳（DateTime 只是 string subtype，schema 解析后再转换会改变字节）、不做 Unicode normalization、不定义 schema；不同版本/时区/平台仍可能导出不同字节。[R53]
- **append-only 与删除权冲突。** EPRS 报告指出加密数据对持密钥者仍是个人数据；盐化或 peppered hash 不自动匿名化，仍可能通过 singling out、linking、inference 识别；DLT 场景下无法保证所有节点删除本地副本。OpenAI 2023-03-20 事故中，共享连接池损坏导致 1.2% 的活跃 ChatGPT Plus 订阅者在约九小时窗口内暴露姓名、邮箱、支付地址、卡类型和末四位、有效期。[R54]
- **模型调用重放不可靠。** temperature 0 仍有 80 种 completion；同一歧义位置 992 次生成 Queens, New York、8 次 New York City；batch-invariant 后一致但延迟明显增加。把「重放模型」当审计手段会制造第二个不可信事实。[R49]
- **单次 trace 与 LLM 判定不足以证明可靠性。** τ-bench 的 pass^8 <25%；失败归因 53.5%/14.2%/11%；AgentRewardBench 最佳 judge 约 30% 假阳性；LLM judge 有位置/冗长/自我偏好偏差。审计必须记录原始事实与判定者类型，不能把 judge verdict 当客观真值。[R39][R29][R30][R38][R51]
- **自我验证是循环。** 无外部反馈的自我纠错会失败；Kiana SEC-01 的审批快照重算必然相等、attestation 自签自验，说明「同一主体自证」不能作为独立验收。[R50][R21]
- **证据引用会过期，缓存会返回错误结果。** 陈旧工具观察会主动误导（15/17、13/17 样本；+88.2pp、+76.5pp）；TVCache 只有完整历史工具调用序列匹配才安全；朴素缓存会返回错误结果。[R57]
- **多 Agent 与省 token 都可能反向。** 多 Agent 可到 −70.0%；省三分之二 token 的配置在 Terminal-Bench 上慢 20–80%。审计评测必须同时看质量、成本、延迟，不能只数 token 或只数成功。[R58][R59]
- **现有开放实现的数字不能直接当 Kiana 的预算。** AgentSight 只有论文自测、无第三方复现；Dapper/Pivot 是 Google/Brown 的生产/实验环境；Langfuse 依赖 ClickHouse；这些开销与 Kiana 的单机 LocalSet、`!Send`、同步 SQLite/JSONL 路径不同。Kiana 必须本地基准校准。[R40][R43][R26][R1]

### 证据如何改变设计

1. 采样 trace 只能做诊断，不能做审计（D1/D7）。
2. 状态与事件必须同事务，否则双写必然不一致（D2/D11）。
3. 事件 id、顺序、分页必须确定性/keyset，不能靠墙钟或 trace（D3）。
4. 导出必须是 schema 级 canonical form，JCS 不够（D9）。
5. 哈希链必须配 checkpoint、空段证明、外部锚和持续校验；签名是可选层（D10/D14）。
6. 未知事件必须保留并显式计数，不能静默忽略（D4/D5）。
7. 决策记录必须在决策时刻写，且判定者与执行者分离（D6）。
8. 成本必须按 attempt、缓存、重试、价格版本归因；不知道就标 unreported（D8）。
9. 重放只能读已记录输出或做纯投影，不能重跑模型（D13）。
10. 保留必须承认删除权与不可变性的冲突，用最小元数据 + 加密粉碎 + tombstone（D12）。

## 设计决策（D1, D2...）

### D1 双层事件模型：审计账本不采样，诊断遥测可采样

- **决策**：建立两层。审计层是 append-only 的 `AuditEvent` 账本：C0 事件与业务同事务 100% 持久，C1 事件不采样、至少一次投递，任何丢失必须显式写 `audit.gap`；两者都不因遥测配置关闭。诊断层是 OTel span/metric/log，可采样、可丢弃、可由审计事件派生，但审计层绝不从诊断层反推。判据：需要回答「是否发生过、谁做的、依据哪版」的事实进审计；需要回答「慢在哪、调用链多深」的进遥测。
- **理由**：采样 trace 是代表性子集，head 采样不能保证错误 trace 被采；审计要求穷尽。把两者混在一起，要么审计被采样截断，要么为了审计把全量 trace 打开导致两位数延迟。
- **依据（引用编号）**：[R43][R44][R8][R45][R20]。
- **反面证据与应对**：Dapper 1/1 采样 +16.3% 延迟、AgentSight 平均 2.9%、Pivot 0.2%，说明全量观测有成本；应对是审计只记最小结构化事实（id、digest、引用、枚举），不记正文；C1 事件批量落盘，C2 诊断保持可采样。OTel 文档说 1% 也能「代表」总体，但这是统计代表性，不是审计穷尽性；因此采样只用于诊断层。
- **被否决的备选**：把 OTel trace 当审计账本；为了「完整」全量采集所有 span；只记 metrics 不记事件；让审计跟着遥测采样率走。

### D2 复用 Work 账本的同事务 journal，header 仍是唯一状态权威

- **决策**：Work/Run 状态迁移事件不另建第二状态日志。02 在同一个 durable 事务里做 `header.revision += 1` 并写 journal；审计模块只读消费该 journal，并追加审计专属事件（审批、验收、上下文版本、证据引用/读取、usage、access、retention、export seal、gap）。非 Work 域的关键事件通过 `audit_outbox` 与业务操作同事务提交。审计事件永远不能反推或覆盖 header；不做事件溯源。
- **理由**：header 与事件分事务写必然出现 journal 领先或 header 领先，二者都要额外修复逻辑；纯事件溯源重放要重新执行模型/工具，非确定且有外部副作用。02 已明确 header 是唯一权威、journal 不领先、事件 `WorkEventSink` 不是权威。
- **依据（引用编号）**：[R22][R23][R46][R47][R60][R61]。
- **反面证据与应对**：Fowler 列出的 event sourcing 代价（重放慢、外部副作用、代码版本）说明不能把事件当权威；但只靠 header 又没有历史，事故无法复盘。应对是「header 当前状态 + 同事务 journal 历史 + 审计投影」三件事分工，不互相替代。02 的 journal 目前是设计、未实现；P0 的 WP24 审计包先只读投影现有 work doc 与 session JSONL，P1 再接入 journal，避免被未实现依赖阻塞。
- **被否决的备选**：审计模块自己记所有状态变化（第二权威）；纯事件溯源重建 Work 状态；先改 header 再异步补事件；用 `WorkEventSink` 当审计账本。

### D3 确定性 event_id + writer_seq/append_seq，不靠墙钟或 trace_id 排序

- **决策**：`event_id = sha256(schema_name|schema_version|work_uid|event_kind|producer_id|producer_seq|payload_digest)`，小写 hex。每个 producer（session/device/process）维护持久化的单调 `producer_seq`，进程重启时从账本或 outbox 恢复；账本分配全局 `append_seq`。账本内顺序 = `append_seq`；跨段/跨设备只声明因果 `caused_by_event_id`，不伪造全序。查询排序用 `(event_time_ms, event_id)` 做稳定展示，但分页游标用不透明 `(append_seq)`；`trace_id`/`span_id` 只做关联字段，不参与身份、去重或排序。
- **理由**：墙钟有偏斜，W3C traceparent 可伪造，`(request_time,id)` 分页会漏页/重页；重试与多客户端会重复投递，确定性 id 才能幂等去重。
- **依据（引用编号）**：[R2][R27][R48][R16][R18][R41]。
- **反面证据与应对**：`append_seq` 只是本账本局部顺序，跨设备不能当全局顺序；应对是显式 `order: "local" | "causal" | "unknown"`，跨设备合并时按 `caused_by` 拓扑排序，缺父事件则标 `order_unknown`，不猜。producer_seq 持久化失败时递增 `producer_epoch` 并写 `seq_gap`，让缺口可见。确定性 id 与随机 id 相比可能暴露内容关联，但 payload_digest 只用于去重，不用于加密；敏感事件仍走脱敏。
- **被否决的备选**：UUIDv4 随机 id；只靠 `(timestamp,id)`；用 trace_id 当 event_id；用 offset 分页；让每个进程从 0 重新计数。

### D4 schema 版本化：写严格、读宽容但保留未知、显式 upcast

- **决策**：事件 schema 用 `audit.event.<domain>.<name>` + `major.minor`。writer 严格：未知必填字段、类型不符、超长未声明字段一律拒绝写入（C0 事件拒绝业务操作，C1 记录诊断并进 outbox 重试）。reader 宽容但不安逸：未知字段原样保留在 `ext` 并参与 digest；未知事件类型不丢弃，包成 `UnknownEvent { vendor, schema, raw_canonical, digest }`，计入 `unknownKinds`；只有注册过的 `upcast` 才能把旧版本升到新版本，且记录 `upcast_from`。major 变更必须新增事件类型，旧 reader 必须能原样保留并导出。
- **理由**：Avro/Protobuf 的 writer/reader schema 与未知字段跳过是成熟规则；RFC 9413 明确容忍意外输入会掩盖问题、使缺陷固化（原文用 `entrenched`，不是 `ossification`，已修正）；open-swe 写入 `extra=forbid`、读取 `extra=ignore` 的分界可直接借鉴。
- **依据（引用编号）**：[R24][R56][R13][R14]。
- **反面证据与应对**：宽容 reader 可能把语义错误藏起来；应对是「保留但不用」：未知事件不参与时间线语义、不参与状态推导，只计数并原样导出；`upcast` 必须是纯函数、带 golden、不能访问 I/O。严格 writer 会让旧客户端写不进新字段；应对是 minor 只增可选字段，新增必填字段必须升 major 并走迁移。
- **被否决的备选**：静默忽略未知字段；reader 遇到新版本直接失败整个包；只写 JSON Schema 不做代码级注册表；把所有扩展塞进一个自由 `metadata` 字符串。

### D5 封闭事件注册表 + 类型化 payload + vendor 扩展

- **决策**：事件类型是封闭注册表，核心集合固定：`work.created/state_changed`、`run.started/finished/failed`、`task.assigned/completed`、`approval.requested/decided`、`acceptance.granted/rejected`、`context.revision_bound`、`evidence.produced/read/verdict`、`usage.recorded`、`decision.recorded`、`access.recorded`、`retention.tombstoned`、`export.sealed`、`audit.gap`、`replay.started/finished`、`policy.decided`。每个核心类型有 Rust enum 变体和 typed payload；vendor/实验事件必须用 `x-<vendor>.<name>` 命名空间，payload 走 `ext`，但仍需 schema 与 digest。事件类同时声明 `AuditClass`（C0/C1/C2）与脱敏策略。
- **理由**：查询、脱敏、保留、UI 都需要语义；stringly-typed 事件会腐烂；Langfuse 的 domain 类型、Linear 的五类活动、Mastra 的动作目录都说明「类型化 + 目录校验」可行。PROV-AGENT 也说明 provenance 需要统一的实体/活动/代理关系。
- **依据（引用编号）**：[R3][R9][R10][R28][R31][R32]。
- **反面证据与应对**：注册表会膨胀，新增事件要改代码；应对是核心集合小而稳定，vendor 扩展不进入核心查询语义；新增核心类型必须同时提交 schema、golden、脱敏规则、保留类。类型化会限制模型自创事件；应对是模型只能产生 `decision.recorded` 的受限 payload，不能自造事件类型。
- **被否决的备选**：一个通用 JSON blob + `type: string`；用 span name 当事件类型；让扩展开发者随意写事件；把事件类型和 UI 文案绑定。

### D6 决策在决策时刻记录：actor、上下文版本、证据引用、判定者独立性

- **决策**：审批、验收、重试、终止、换模型、verifier verdict 等决策，必须在决策时刻写 `DecisionRecord`，字段至少：`decision_id`、`actor {kind: user|pm|worker|policy|verifier|system, id, agent_profile, model_id}`、`work_uid/run_id/task_id`、`context_binding {revision_id, final_request_digest, policy_version, focus_applied}`、`evidence_refs [{evidence_id, version, digest, scope}]`、`inputs_digest`、`verdict_source {human|controlled_test|llm_judge|rule}`、`verifier_separation {independent: bool, self_attested: bool}`、`reason`（可脱敏）。决策者不能同时是唯一 verifier；`self_attested=true` 必须显式出现，不能伪装成独立验收。上下文不可用时写 `context_binding: null` + `context_unavailable_reason`，不得事后补造 revision。
- **理由**：要回答「谁在哪个版本上、依据哪份证据、做了什么决定」；SEC-01 已自述审批快照字段批准后重算必然相等、SubagentTurn 自签自验；LLM 无外部反馈时自我纠错会失败，LLM judge 有系统性偏差，所以判定者类型与独立性必须记录，不能把 verdict 当客观真值。
- **依据（引用编号）**：[R19][R21][R50][R51][R32]。
- **反面证据与应对**：决策时记录会增加延迟和敏感信息；应对是只记结构化最小字段，`reason` 可脱敏/可空，正文不进审计。模型可能不暴露内部选择；应对是记录可观测的 inputs/outputs 与 `model_id/profile`，不假装记录「内心」。决策后补记会失真；应对是 C0 决策与业务同事务，C1 决策进 outbox，禁止事后从 transcript 反推。
- **被否决的备选**：只记最终状态；事后用 LLM 从对话重建决策；只记 actor 不记上下文版本；把 PM 自评当独立验收。

### D7 跨 Agent/进程 trace：W3C 线格式 + 权威 Kiana ID，trace 只做关联

- **决策**：沿用已实现的 W3C `traceparent`/`tracestate` 传播；每次委派、工具调用、重试创建子 span。审计事件同时携带 `trace_link {trace_id, span_id, parent_span_id, trace_flags}` 与权威 `work_uid/run_id/agent_id/task_id/attempt_id`。跨进程通过 bash 子进程环境变量与 RPC 头传播；`trace_id` 不参与 event_id、去重、排序或权限判断。trace 缺失时事件照常写，标 `trace_missing=true`；跨设备阶段先只记 `origin_device_id` 与 `caused_by`，不承诺全局 trace 树。
- **理由**：W3C 是现有实现且可互操作；Dapper 的 span 树与 Pivot 的因果 join 证明关联有价值；但 traceparent 可伪造、中间层可改写、sampled flag 只是建议，不能做身份或审计完整性依据。
- **依据（引用编号）**：[R27][R48][R25][R64]。
- **反面证据与应对**：`tracestate` 有 32 项/256 字符限制，子进程可能剥离环境变量，第三方 provider 可能不回传 trace；应对是审计不依赖 trace，缺失只标字段；不因 trace 缺失拒绝操作。跨设备没有可信全局 trace，应对是分阶段，先单机。
- **被否决的备选**：自造私有 trace 头；把 trace_id 当事件身份；为了 trace 完整而阻塞工具调用；在 v1 做跨设备全局 trace。

### D8 成本与延迟归因：per-attempt usage ledger，三态记账，价格版本

- **决策**：每次模型 API 调用写一条 `UsageRecord`（不是一个 Run 汇总）：`provider/model`、`input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_write_5m_tokens`、`cache_write_1h_tokens`、`cache_write_unknown_tokens`、`reasoning_tokens`（若 provider 提供）、`attempt_index`、`retry_of`、`backoff_ms`、`latency_ms`（单调时钟）、`query_source`（main/subagent/auxiliary）、`price_book_version`、`status: recorded|unreported|partial`。成本用整数微美元 + 价格表版本计算，不把浮点金额当唯一事实；缓存折扣按字段分别计价，不把共享缓存折扣猜给某个 Work，单列 `cache_savings_unallocated`。总 token 公式按 provider 语义：Anthropic 为 `input + cache_creation + cache_read`，`input` 不含缓存。
- **理由**：token 总数不等于成本；缓存写入/读取倍率不同；五层重试可放大 243 倍；provider 失败时可能不报 usage，Mastra 用 `{status:'unreported'}` 而不是 0。Claude Code 按 `query_source` 归因、cache 分列，是可借鉴的最小字段集。
- **依据（引用编号）**：[R55][R7][R11][R37]。
- **反面证据与应对**：`request_id` 并非每条 Claude Code 事件都有，`client_request_id` 只在第一方 API 的 api_request/api_error 出现（已修正），所以不能依赖它们做唯一关联；应对是用 Kiana 自己的 `attempt_id` 为主键，provider 字段只作辅助。价格会变；应对是 bundle 内嵌 `price_book_version` 与费率快照，读端不重新查价。共享缓存无法公平分摊；应对是单列未分配节省，不伪造 per-Work 成本。
- **被否决的备选**：只记 token 总数；读时用全局价格表重算；把重试合并成一次调用；把 unreported 当 0；按用户数平均分摊缓存折扣。

### D9 确定性审计包：schema 级 canonical form，兼容 WP24 v1 信封

- **决策**：P0 严格实现 WP24 的 `bundleVersion:1` 信封：`{"bundleVersion":1,"digest":"<64 位小写 hex>","payload":"<canonical kiana-json 字符串>"}`，`sha256(payload 的 UTF-8 字节)==digest`。payload 顶层字段按固定 schema 顺序写，自由 map 用 `kiana_json::sort_js_keys`，数组按显式业务键排序（如 `(time,id)`）；不写导出时间、hostname、用户名、绝对路径、进程 pid；路径归一化为相对 workdir/state root 的相对路径，无法相对化时只留 `basename + sha256`；`transcript.truncated`、`skippedLines`、`unknownKinds`、空数组都显式出现；重复导出同一 Work 必须逐字节一致。P2 的 `bundleVersion:2` 是分段归档（manifest + segments），v1 继续可读，不改变 v1 字节。
- **理由**：JCS 只保证 JSON 表示层，不处理时间戳、Unicode normalization、schema 语义；可复现构建要求同一输入逐位一致；WP24 已把 v1 信封、路径归一化、原子写、8 MiB 转录扫描、跨入口 golden 定为验收条件。
- **依据（引用编号）**：[R53][R34][R52][R33][R63]。
- **反面证据与应对**：JCS 的键排序/数字规则仍可作为底层，但不能直接拿 JCS 当审计 canonical form；应对是 schema 级规则 + 整数金额 + 不写浮点 + 字符串原样 + 不做 Unicode normalization。`serde_json::to_string` 的键序/数字格式不受控；应对是全链路 `kiana-json`，代码审查 grep 禁止 `serde_json::to_string|to_vec|to_writer`。`bundleVersion:1` 的 payload 是字符串，外层信封本身不是 canonical JSON；应对是信封由固定模板拼接或 `kiana-json` 构造，测试逐字节断言。
- **被否决的备选**：直接用 JCS 序列化整个包；pretty-print；把导出时间/主机名写进 payload；把绝对路径裁成 basename 就算归一化；用 zip 的 mtime 作为包元数据；为了「可读」加注释字段。

### D10 完整性与防篡改：段内哈希链 + 段间链 + checkpoint + 空段证明 + 外部锚

- **决策**：账本按段（segment）封口。每个 `SegmentManifest` 记录 `segment_seq`、`first_append_seq/last_append_seq`、`event_count`、`first_event_id/last_event_id`、`prev_segment_digest`、`segment_digest = sha256(canonical manifest header + "\n" + canonical events)`、`empty_ranges`、`unknown_kinds`、`truncations`。段内每条事件带 `prev_event_digest` 形成链；段间用 `prev_segment_digest` 成链；每 N 段生成 `Checkpoint {segment_range, merkle_root, prev_checkpoint_digest}`，Merkle 叶为段摘要、内部节点域分离（叶 0x00、内部 0x01，32 字节 root）。空段也要封口并写入 checkpoint，`empty_ranges` 明确「这段没有事件」，而不是「这段缺失」。`verify` 返回 `VerifyReport {ok, chain_broken_at, first_bad_event, checked_segments, checked_events, anchor_status}`。外部锚是可选但推荐：把 checkpoint digest 追加到用户指定的 append-only 文件、git commit 或远端；没有锚时只能证明「内部一致」，不能证明「没被整段替换」。签名不在 v1：工作区当前只有 sha2/hex/base64，没有签名 crate；v1 决定不引入签名，先用哈希链 + checkpoint + 外部锚。P3 提供可选签名：新增固定版本 `ed25519-dalek` 并同步 `ARCHITECTURE.md` 附录 A，或复用系统 SSH 签名，绝不自研密码学。
- **理由**：CloudTrail 的每小时 digest + previousDigest + 空 logFiles + backfill 是可操作的工程形态；CT 的 Merkle/STH/consistency 证明成熟；Crosby 明确 hash chain 必须被审计、至少一个 auditor 不可腐蚀。Kiana 本地单机没有 KMS，必须把保证边界写清楚。
- **依据（引用编号）**：[R5][R6][R35][R36]。
- **反面证据与应对**：CloudTrail 自己承认关闭校验一小时后断链、补发期间链可能暂时看起来断、不能证明封口前没漏记；应对是 `verify` 区分「链断」「空段」「未封口」「锚定」四种状态，导出包标 `integrity: strong|degraded|unverifiable`，不把「没发现篡改」说成「没漏记」。hash chain 不能防主机被完全攻陷；应对是外部锚 + 独立 auditor + 定期演练。签名密钥会丢/轮换；应对是签名可选、密钥轮换事件、旧 checkpoint 保留公钥指纹。
- **被否决的备选**：不做链只存 sha256；每条事件单独签名；用区块链/DLT（EPRS 指出无法保证所有节点删除）；自研 HMAC 当签名；把「有 hash」宣传成「防篡改」。

### D11 失败语义分级：C0 同事务 fail-closed，C1 持久批量 + 对账，C2 诊断 fail-open

- **决策**：每个事件类型在注册表里声明 `AuditClass`：
  - **C0 关键**：审批 request/decide、验收 grant/reject、证据 verdict、敏感 evidence read、export seal、retention tombstone、Work 状态迁移（经 02 journal）。必须与业务操作同一 durable 事务提交；写不进去就拒绝业务操作，返回 typed `AuditUnavailable`，不能生成「没有审计的审批/验收/导出」。
  - **C1 账本**：usage、tool/step 结果、context revision、timeline 索引、非敏感 access、replay 标记。走 `audit_outbox` 批量持久化，至少一次投递；失败时业务继续，但必须写 `audit.gap` 并在 `audit status` 可见；outbox 未清空前不删。
  - **C2 诊断**：UI 摘要、heartbeat、性能采样。fail-open，失败只计数，不阻塞业务。
  写入结果三态：`Committed | NotCommitted | Unknown`。只有 `NotCommitted` 允许重试；`Unknown` 一律隔离、标记 `quarantined`、进入人工/自动对账，绝不盲目重放（避免重复事件）。
- **理由**：Langfuse 变更审计 fail-open、读取审计 fail-closed 的分界证明「按事件类声明」可行；Kubernetes 默认异步会丢、blocking-strict 会拒请求，说明不能全局一个策略；deer-flow 的 UNKNOWN 隔离是避免重复事件的关键；open-swe 的 3 秒 shield 吞失败是不可接受的盲点。
- **依据（引用编号）**：[R1][R4][R12][R17][R45]。
- **反面证据与应对**：C0 同事务会增加延迟和锁竞争，极端情况下让审批不可用；应对是 C0 记录只含最小字段（id、decision、digest、actor），不写大 payload；C0 列表由代码注册表控制并季度复核。C1 gap 会削弱完整性；应对是 gap 自身可见、导出标 degraded、每日对账。分类错误会把关键事件降级；应对是新增事件必须显式选类，默认拒绝（不能默认 C2）。
- **被否决的备选**：所有事件 fail-closed（可用性灾难）；所有事件 fail-open（审计说谎）；best-effort 一把梭；只按后端（文件/DB）统一策略，不按事件类。

### D12 隐私、脱敏与保留：捕获默认关闭、写入前脱敏、按 Work/主体加密粉碎 + tombstone

- **决策**：内容捕获默认关闭（沿用 `kiana.telemetry.capture_content`，只有显式 `"true"` 开启）；审计默认只存引用、digest、枚举、摘要，不存完整 prompt/tool payload。脱敏在 append 之前做：已知 secret 模式、环境变量值、home 路径、凭据字段；命中即替换并记 `redactions` 计数，原文不进账本。保留矩阵：核心决策/状态/审批/验收元数据永久（企业可配更长，但不短于产品合规下限）；诊断类 C2 默认 30 天；usage/cost 默认 13 个月；原始会话 JSONL 不受审计保留策略影响，永不因审计删除或改写；证据载荷由 15 模块按其保留策略处理。删除敏感载荷用按 Work/主体派生的数据密钥加密，删除密钥即 crypto-shredding，账本保留 `retention.tombstoned {subject, key_id, reason, at}`，导出显示 `shredded=true`，不保留明文。legal hold 覆盖删除；删除前必须可导出。哈希/盐化不宣传为匿名化。
- **理由**：EPRS 指出加密数据对持密钥者仍是个人数据、盐化/peppered hash 不自动匿名化、DLT 无法保证所有节点删除；OpenAI 共享缓存事故说明跨用户泄露的真实代价；Langfuse 的审计保留不可配置且项目保留不适用，Kiana 需要自己的矩阵；15 模块已定义证据保留 PINNED→RETIRING→DELETING→COLLECTED 与 tombstone。
- **依据（引用编号）**：[R42][R54][R4][R62]。
- **反面证据与应对**：crypto-shredding 的密钥丢失会导致证据永久不可读；应对是密钥分层、备份、轮换与 `key_unavailable` 状态，不把丢密钥当删除成功。脱敏有漏报/误报；应对是规则版本化、测试语料、导出时二次扫描，漏报则标 `redaction_uncertain` 并拒绝 `--require-clean` 导出。保留会删除历史；应对是 tombstone 永久保留、删除前导出、legal hold。内容捕获关闭会让某些「模型到底看了什么」无法回答；应对是记录 context revision + final_request_digest + source_entry_ids，正文仍在原始 JSONL（只读），审计不复制。
- **被否决的备选**：默认存全量 prompt/tool payload；删除审计行；用 hash 当匿名化；把 DLT 当不可删除；为了「完整」永久保留所有诊断。

### D13 查询与 replay：keyset 游标、纯投影 replay 与受限执行 replay，不重跑模型

- **决策**：查询 API 用 keyset：账本内 `append_seq`，展示排序 `(event_time_ms, event_id)`；游标是不透明编码的 `(append_seq)` 或 `(event_time_ms, event_id)`，默认 50、最大 200，禁止 OFFSET；并发追加下不重不漏。查询本身记 `access.recorded`（敏感查询 C0，普通查询 C1）。Replay 分两种：
  - **投影 replay**：对审计事件做纯函数投影，重建时间线/状态视图/成本汇总，无副作用、不调模型、不写 live 状态；必须带 `projection_version`，同事件+同版本输出 hash 相同。
  - **执行 replay**：只从已记录的 step outputs/工具结果重放（DBOS 式），在沙箱里，`allow_model_calls=false`，`allow_external_side_effects=false`；缺记录则 `unreplayable`，不补造。恢复执行是 20 模块的职责，不借 replay 改 live 状态。
  评测复用：`replay_case_id`、`trials`、`pass^k` 写入评测侧，审计只提供不可变输入与哈希。
- **理由**：offset 分页在并发追加下会重复/跳过；事件溯源重放慢且有外部副作用；模型调用 temperature 0 仍不可复现；τ-bench 的 pass^k 说明单次成功不是可靠性证据。DBOS 的 operation_outputs 证明「读已记录输出」可行。
- **依据（引用编号）**：[R2][R41][R15][R49][R39][R47]。
- **反面证据与应对**：投影代码升级会导致同一事件不同输出；应对是 `projection_version` 固定、golden、旧版本保留；执行 replay 依赖完整记录，缺输出时不可重放；应对是显式 `unreplayable` + 原因，不把缺失当成功。replay 可能泄露敏感数据；应对是沙箱、脱敏视图、访问审计。跨设备 replay 没有全局顺序；应对是只支持单账本/因果已知范围，`order_unknown` 拒绝执行 replay。
- **被否决的备选**：重跑模型来「复现」决策；用 replay 直接改 live 状态；offset 分页；把投影结果写回账本；把 replay 当恢复执行。

### D14 审计自观察、三源对账与持续校验：verify/status/gap/backfill + 独立审计者

- **决策**：提供 `kiana audit status --json` 与 `kiana audit verify <bundle|ledger> --json`；status 显示最后段/最后 checkpoint、链状态、gap 数、unknown 数、unreported usage、retention pending、outbox 积压；verify 做段链、事件链、Merkle/consistency、空段、digest、锚状态检查。每日后台校验最近 N 段与外部锚；发现断链/缺段写 `audit.gap`/`chain_broken`，不自动修复历史；必要时从 outbox/会话只读回填，回填事件带 `backfilled=true` 与来源。启动时做三源对账（header / journal / session 文件），不一致冻结为 `NeedsManualReconciliation`，审计只报告不裁决。导出时若链断：默认 `integrity: degraded` + exit 2（无法判定），`--require-intact` 才拒绝；绝不静默输出「干净」包。独立审计者：verify 可由另一进程/用户运行，锚存放在账本之外；本地单机没有真正独立的第三方，文档必须写明这是「可被外部复核」而不是「已独立审计」。
- **理由**：Crosby 要求持续审计和至少一个不可腐蚀 auditor；CT 的 monitor 需要比对 STH/consistency；CloudTrail 的补发与断链说明运维面必须可见；02 的三源对账需要审计侧提供只读证据。
- **依据（引用编号）**：[R35][R36][R5][R6][R61]。
- **反面证据与应对**：自检不是独立审计；应对是外部锚 + 独立 verify + 文档限制；主机被攻陷可伪造未来链；应对是锚在外部、定期导出、密钥分离。后台校验有成本；应对是增量校验 + 每日全量抽样；gap 回填可能重复；应对是确定性 event_id 幂等 + `backfilled` 标记。导出 exit 2 会让 CI 失败；这是有意的，CI 应区分「确定失败」和「无法判定」。
- **被否决的备选**：只在导出时校验；相信自己的账本不需要外部锚；自动修复断链；把 gap 静默丢弃；把本地自检宣传成第三方审计。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// kiana-audit/src/ids.rs —— 纯类型，不依赖 kiana-session，避免循环依赖
pub type Digest32 = [u8; 32];
pub type EventId = Digest32;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkUid(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AgentId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AttemptId(pub String);

// kiana-audit/src/schema.rs
pub struct EventSchema {
    pub name: &'static str,       // "audit.event.approval.decided"
    pub version: (u16, u16),      // major.minor；major 变更必须新类型
    pub class: AuditClass,
}

pub enum AuditClass {
    C0Critical,   // 与业务同事务；写失败拒绝业务
    C1Ledger,     // outbox 批量；失败写 gap，可对账
    C2Diagnostic, // fail-open，只计数
}

pub enum AuditEventKind {
    WorkCreated { objective_digest: Digest32 },
    WorkStateChanged { from: String, to: String, revision: u64 },
    RunStarted { run_id: RunId, profile: String, model_id: String },
    RunFinished { run_id: RunId, status: String, terminal_seq: u64 },
    TaskAssigned { task_id: TaskId, agent_id: AgentId },
    TaskCompleted { task_id: TaskId, result_digest: Digest32 },
    ApprovalRequested { request_id: String, kind: String, policy_version: u32 },
    ApprovalDecided { request_id: String, decision: String, reason_digest: Option<Digest32> },
    AcceptanceGranted { criteria_digest: Digest32, evidence_refs: Vec<EvidenceRef> },
    AcceptanceRejected { criteria_digest: Digest32, reason_digest: Digest32 },
    ContextRevisionBound { revision_id: String, final_request_digest: String, policy_version: u32 },
    EvidenceProduced { evidence_id: String, version: u64, digest: Digest32 },
    EvidenceRead { evidence_id: String, version: u64, accessor: ActorRef },
    EvidenceVerdict { evidence_id: String, verdict: String, verifier: VerifierRef },
    UsageRecorded(UsageRecord),
    DecisionRecorded(DecisionRecord),
    AccessRecorded { resource: ResourceRef, outcome: AccessOutcome },
    RetentionTombstoned { subject: SubjectRef, key_id: String, reason: String },
    ExportSealed { bundle_digest: Digest32, range: SegmentRange },
    ReplayStarted { mode: ReplayMode, source: Digest32 },
    ReplayFinished { mode: ReplayMode, output_digest: Digest32, unreplayable: bool },
    PolicyDecided { policy_id: String, decision: String, policy_version: u32 },
    AuditGap { reason: String, expected: Option<u64>, observed: Option<u64> },
    Unknown { vendor: String, schema: String, raw_canonical: String, digest: Digest32 },
}

pub struct AuditEvent {
    pub schema: EventSchema,
    pub event_id: EventId,              // sha256(schema|...|payload_digest)
    pub work_uid: Option<WorkUid>,
    pub run_id: Option<RunId>,
    pub task_id: Option<TaskId>,
    pub agent_id: Option<AgentId>,
    pub attempt_id: Option<AttemptId>,
    pub actor: ActorRef,
    pub trace: Option<TraceLink>,       // 只做关联，不参与 id/排序
    pub payload_digest: Digest32,
    pub kind: AuditEventKind,
    pub producer: ProducerId,           // session/device/process
    pub producer_seq: u64,              // 持久化单调；重启从账本恢复
    pub producer_epoch: u64,            // 计数器丢失时递增，缺口可见
    pub occurred_at_ms: i64,            // 观察时间；不作为全序
    pub order: EventOrder,              // Local | Causal | Unknown
    pub prev_event_digest: Option<Digest32>,
    pub extensions: BTreeMap<String, String>, // 未知字段原样保留，参与 digest
}

pub struct TraceLink {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent_span_id: Option<[u8; 8]>,
    pub trace_flags: u8,
}

pub struct ActorRef {
    pub kind: ActorKind,                // User | Pm | Worker | Policy | Verifier | System
    pub id: String,
    pub agent_profile: Option<String>,
    pub model_id: Option<String>,
}

pub struct EvidenceRef {
    pub evidence_id: String,
    pub version: u64,
    pub digest: Digest32,
    pub scope: String,                  // 适用版本/路径/环境
}

pub struct ContextBinding {
    pub revision_id: String,
    pub final_request_digest: String,
    pub policy_version: u32,
    pub focus_applied: bool,
}

pub struct DecisionRecord {
    pub decision_id: String,
    pub actor: ActorRef,
    pub work_uid: WorkUid,
    pub run_id: Option<RunId>,
    pub task_id: Option<TaskId>,
    pub context: Option<ContextBinding>, // 不可用则 None + reason
    pub context_unavailable_reason: Option<String>,
    pub evidence_refs: Vec<EvidenceRef>,
    pub inputs_digest: Digest32,
    pub verdict_source: VerdictSource,   // Human | ControlledTest | LlmJudge | Rule
    pub verifier_separation: VerifierSeparation,
    pub reason_digest: Option<Digest32>, // 正文可脱敏，不强制入账
}

pub struct VerifierSeparation {
    pub independent: bool,
    pub self_attested: bool,             // 必须显式为 true 或 false，不能省略
}

pub struct UsageRecord {
    pub attempt_id: AttemptId,
    pub provider: String,
    pub model_id: String,
    pub query_source: QuerySource,       // Main | Subagent | Auxiliary
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
    pub cache_write_1h_tokens: u64,
    pub cache_write_unknown_tokens: u64,
    pub reasoning_tokens: Option<u64>,
    pub attempt_index: u32,
    pub retry_of: Option<AttemptId>,
    pub backoff_ms: u64,
    pub latency_ms: u64,                 // 单调时钟
    pub price_book_version: String,
    pub status: UsageStatus,             // Recorded | Unreported | Partial
    pub cost_micro_usd: Option<u64>,     // None 表示无法计价，不写 0
    pub cache_savings_unallocated_micro_usd: Option<u64>,
}

// kiana-audit/src/ledger.rs
pub enum WriteOutcome { Committed, NotCommitted, Unknown }

pub trait AuditSink {
    /// C0：调用方必须把 auditing 放进同一个持久化事务；失败即返回 Err，业务回滚。
    fn append_same_commit(&self, batch: &[AuditEvent]) -> Result<(), AuditError>;
    /// C1：写 outbox，至少一次；返回 Unknown 时调用方不得重试，交给对账。
    fn append_batched(&self, batch: &[AuditEvent]) -> Result<WriteOutcome, AuditError>;
}

pub trait AuditStore {
    fn append(&self, events: &[AuditEvent], class: AuditClass) -> Result<WriteOutcome, AuditError>;
    fn query(&self, q: &AuditQuery, cursor: Option<AuditCursor>) -> Result<AuditPage, AuditError>;
    fn seal_segment(&self, range: SegmentRange) -> Result<SegmentManifest, AuditError>;
    fn verify(&self, req: &VerifyRequest) -> Result<VerifyReport, AuditError>;
}

pub struct AuditQuery {
    pub work_uid: Option<WorkUid>,
    pub run_id: Option<RunId>,
    pub kinds: Vec<String>,
    pub actor_id: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: usize,                    // 默认 50，最大 200
}

pub struct AuditPage {
    pub events: Vec<AuditEvent>,
    pub next_cursor: Option<AuditCursor>, // 不透明；禁止 offset
    pub has_more: bool,
}

pub struct SegmentManifest {
    pub segment_seq: u64,
    pub first_append_seq: u64,
    pub last_append_seq: u64,
    pub event_count: u64,
    pub first_event_id: Option<EventId>,
    pub last_event_id: Option<EventId>,
    pub prev_segment_digest: Option<Digest32>,
    pub segment_digest: Digest32,
    pub empty_ranges: Vec<SegmentRange>, // 显式「这段没有事件」
    pub unknown_kinds: BTreeMap<String, u64>,
    pub truncations: u64,
}

pub struct Checkpoint {
    pub checkpoint_seq: u64,
    pub segment_range: SegmentRange,
    pub merkle_root: Digest32,          // 叶 0x00 / 内部 0x01
    pub prev_checkpoint_digest: Option<Digest32>,
    pub anchor_ref: Option<String>,     // 外部锚位置，不放账本内
}

pub struct VerifyReport {
    pub ok: bool,
    pub integrity: IntegrityLevel,      // Strong | Degraded | Unverifiable
    pub chain_broken_at: Option<u64>,
    pub first_bad_event: Option<EventId>,
    pub checked_segments: u64,
    pub checked_events: u64,
    pub anchor_status: AnchorStatus,
}

// kiana-audit/src/bundle.rs
pub struct WorkAuditBundleV1 {
    pub bundle_version: u32,            // 1
    pub digest: String,                 // 64 位小写 hex
    pub payload: String,                // canonical kiana-json，UTF-8
}

pub struct AuditArchiveV2 {
    pub bundle_version: u32,            // 2
    pub manifest: ArchiveManifest,      // schema、work、range、counts、hashes
    pub segments: Vec<SegmentRef>,      // 路径 + digest
    pub checkpoints: Vec<Checkpoint>,
    pub unknown_events: Vec<UnknownRef>,
    pub integrity: IntegrityLevel,
}

// kiana-audit/src/replay.rs
pub enum ReplayMode { Projection, Execution }

pub struct ReplayPlan {
    pub mode: ReplayMode,
    pub source_digest: Digest32,
    pub projection_version: Option<String>,
    pub step_outputs_dir: Option<PathBuf>, // Execution 模式必填
    pub allow_model_calls: bool,           // 永远 false
    pub allow_external_side_effects: bool, // 永远 false
}

// kiana-session/src/audit_outbox.rs —— 与业务同事务的 outbox，存 session family doc
pub const AUDIT_OUTBOX_DOC: &str = "kiana.audit_outbox"; // version: 1
pub struct AuditOutbox { pub version: u32, pub pending: Vec<AuditEvent>, pub next_seq: u64 }
```

**CLI/API 草图**：

```text
kiana audit status --json
kiana audit query --work <uid> --kind approval.decided --limit 50 --cursor <opaque> --json
kiana audit verify <bundle-or-ledger> --anchor <path> --json   # 0 ok / 1 fail / 2 unverifiable / 6 io
kiana audit export <work> --stdout                             # v1 信封，逐字节稳定
kiana work audit <id> --out <path> [--force]                   # WP24 P0 入口，共用 builder
```

## 与其他模块的接口

| 模块 | 输入到审计 | 从审计读取 | 一致性边界 |
|---|---|---|---|
| 01 goal-contract | 目标/约束版本、验收标准版本 | 目标版本对应的时间线、决策 | 目标变更必须产生 `work.state_changed` 或 `decision.recorded`；审计不判定目标 |
| 02 work-ledger | header revision、同事务 journal、Work 状态迁移 | 按 Work 的完整历史、revision 对账 | header 是唯一状态权威；审计只读 journal，不回写 |
| 03 conversation-focus | 会话/条目 id、focus 切换、上下文可见范围 | 某次请求包含/排除了哪些条目 | 不复制正文；`ContextRevision` 引用即可 |
| 04 human-attention | 审批请求、TTL、提醒、人工接管 | 审批时延、未决项、决策记录 | 审批状态由 04/19 管；审计只记事实 |
| 05 pm-orchestrator | PM 决策、换人、重规划、预算调整 | 决策所依据的上下文版本与证据 | PM 不能成为唯一 verifier；`self_attested` 显式 |
| 06 plan-task-graph | 计划图版本、节点状态、依赖变更 | 计划修订时间线、任务级成本 | 图状态由 06 管；审计只记版本与变更 |
| 07 worker-delegation | 委派、Run/Attempt、Sub-PM 关系 | 跨 Agent trace、迟到回执、重试 | trace 只做关联；Run 身份以 02/07 为准 |
| 08 worker-runtime | step 结果、工具输出摘要、usage | 失败定位、step 成本、replay 输入 | 不存原始大输出；只存 digest/摘要/截断标记 |
| 09 agent-profile-sdk | profile/model/policy 版本、能力声明 | 某 profile 的决策与成本分布 | profile 版本必须进 `DecisionRecord` |
| 10 work-scheduler | 准入/排队/抢占决策 | 等待时间、调度公平性、放弃原因 | 调度状态由 10 管；审计只记事件 |
| 11 budget-governor | 预算阈值、超限事件、usage 汇总 | 实际成本、缓存节省、重试放大 | 审计不裁决预算；只提供成本事实 |
| 12 context-compiler | `ContextRevision` 的 revision_id/final_request_digest/source_entry_ids/degraded_reason | 请求版本与证据绑定 | 引用而非复制；审计不重建请求正文 |
| 13 fact-version-graph | 事实版本、适用范围、失效事件 | 某决策依赖的事实版本 | 事实失效必须可追溯到证据/决策 |
| 14 workspace-environment | workdir/worktree、路径归一化输入、隔离记录 | 路径变更、隔离/合并记录 | 审计不存绝对路径；归一化由共享函数提供 |
| 15 receipt-evidence | evidence id/version/digest、读取、verdict、保留状态 | 证据读取审计、tombstone、导出引用 | 证据载荷/GC 归 15；审计只引用，不复制 |
| 16 acceptance-gate | 验收标准版本、判定、独立测试结果 | 验收决策、证据门、失败原因 | 验收判定归 16；审计只记录，不判定 |
| 18 trust-boundary | 权限/策略决定、拒绝/询问、脱敏规则 | 访问审计、策略版本、拒绝原因 | 审计不重新裁决；策略结果只读 |
| 19 approval-center | 审批记录、决策者、TTL、批量操作 | 审批时间线、未决/超时、self-attested | 审批 UI/状态归 19；审计只记 C0 事实 |
| 20 recovery-failure | 恢复提案/决策、UNKNOWN、replay 标记、对账结果 | 崩溃窗口、未完成副作用、三源不一致 | 恢复执行归 20；审计只记录，不执行 |
| 22 eval-and-gates | 评测运行、trials、pass^k、replay_case_id | 不可变时间线、哈希、成本/延迟 | 评分归 22；审计提供输入与证据 |
| TUI/RPC/desktop | 查询请求 | `AuditPage`/`AuditStatus`/`VerifyReport` | 只读查询 API；不直接读账本文件 |

**写入路径（必须按此顺序）**：

1. 业务操作在 `Storage::commit(&[StorageWrite], adopt, context)` 的同一批中写：Work doc（header/journal）+ `audit_outbox`（C0 事件）。`Storage::commit` 已支持批量原子提交；若 `DocumentStore` 没有批量入口，新增 `commit_batch` 只改 API，不改磁盘格式。[R65]
2. 提交成功后，outbox relay 把 C1 事件追加到账本段；C0 事件在提交前已与 outbox 同批，不会出现「业务成功、审批审计缺失」。
3. relay 失败：`NotCommitted` 可重试；`Unknown` 隔离为 `quarantined`，进入对账；绝不盲目重放。
4. C2 诊断直接走遥测，不进入 outbox。
5. 若 C0 事件发生在独立进程/独立库（例如桌面端审批中心），由该域在自己的 durable 事务中写自己的 outbox，审计只消费；禁止跨库两阶段提交。无法同库同事务时，该事件降级为 C1 + 显式 `audit.gap`，不得声称 C0。

**读取路径**：所有 UI/CLI/RPC 只调用 `AuditStore::query`/`verify`；不直接读 `main.jsonl`、`kiana.work_records`、证据文件。查询本身写 `access.recorded`；敏感查询 C0，普通查询 C1。

## Kiana 现状差距与落地切入点

### 已有基础（本会话已读）

| 能力 | 现状 | 位置 |
|---|---|---|
| 上下文版本 | `ContextRevision` 已有 `revision_id`（会话 id + final digest + 时间 + policy 版本派生）、`source_entry_ids`、`excluded_entries`、`focus_applied`、`status`、`degraded_reason`、`token_estimate`、`final_request_digest`；`WORK_CONTEXT_POLICY_VERSION=2` | `crates/kiana-session/src/work_context.rs:38,717-810` [R19] |
| Work 状态权威 | `kiana.work_records` 由 `Session`/`Tx` 原子读改写；header 是唯一状态权威；`WorkChange`/`commit` 与 `kiana.work.commit` span 已存在 | `crates/kiana-session/src/subagent/work_store.rs:8-40,765,1298-1310,1852-1862,1929`；`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:65` [R60] |
| 权限审计 | `<session>.audit.jsonl`，每行 `kiana-json`；best-effort、拿不到锁就跳过、只写脱敏摘要、`sync_data`；注释明确「审计是观察面，不是安全边界」 | `crates/kiana-session/src/permission_audit.rs:1-45` [R66] |
| 事件流 | `EventFeed` 有 Durable/Volatile、容量 4096、`MAX_AHEAD=1024`、drop-oldest、heartbeat 15s；不是审计存储 | `crates/kiana-rpc-print/src/event_feed.rs:16-24,44-63,206-290,403-437,514` [R20] |
| 遥测 | W3C `traceparent`/`tracestate` 已实现并注入 bash 子进程环境；ContentCapture 默认关闭，只有 `"true"` 开启 | `crates/kiana-telemetry/src/w3c.rs`; `capture.rs:17-57`; `builtin_tools.rs:62-65`; `accessors.rs:224-229` [R64][R42] |
| durable 原子提交 | `Storage::commit(&[StorageWrite], adopt, context)` 支持批量原子持久化；`Tx` 可读 conversation/entry/task；`DocTarget` 支持 session/conversation/task/session-family doc | `crates/kiana-durable/src/types.rs:3657-3945`; `crates/kiana-durable/src/session/session.rs:960-1060` [R65] |
| 审计包计划 | WP24-AC15~19 已定义 `bundleVersion:1` 信封、digest、路径归一化、原子写、0600、8 MiB 转录扫描、TUI/CLI 共用 golden；文件计划在 `kiana-session/src/work_audit.rs`，**尚未实现** | `/tmp/kplan/plan/WP24-work-productization.md:86,175-230` [R63] |
| 相邻设计 | 02 已定义同事务 journal、header 权威、三源对账、`NeedsManualReconciliation`；15 已定义证据保留/导出/tombstone；20 只发恢复事件；22 用时间线哈希与 replay case | 02/15/18/19/20/22 模块文档 [R61][R62][R67] |

### 差距

| 能力 | 差距 | 影响 | 落点 |
|---|---|---|---|
| 审计账本 | 没有 append-only 账本，只有权限审计 JSONL 与 EventFeed | 无法回答跨 Work 的「谁在何时做了什么」 | 新 crate `kiana-audit` |
| 事件 schema | 没有注册表、版本、未知事件保留 | 升级/扩展会静默丢事件或读崩 | `kiana-audit/src/schema.rs` |
| 状态事件 | 02 journal 是设计、未实现；`WorkEventSink` 非权威 | 状态历史与审计事件可能双写不一致 | P0 只读投影；P1 接 journal |
| 决策记录 | 审批/验收/verifier 没有统一 `DecisionRecord` | 无法定位「谁在哪个上下文版本上、依据哪份证据」 | `kiana-session` C0 写入 |
| 成本账本 | 只有 telemetry token，没有 per-attempt usage/价格版本/缓存分列 | 成本归因失真，重试放大不可见 | `kiana-audit/src/usage.rs` |
| 跨 Agent trace | 有 W3C 上下文，但没有权威 work/run/agent/attempt 绑定与审计关联 | trace 与审计事件对不上 | `kiana-audit/src/trace.rs` |
| 查询 | 没有审计查询 API/keyset 游标 | UI/CLI 无法取证 | `kiana-audit/src/query.rs` |
| 完整性 | 没有段链/checkpoint/空段证明/外部锚；工作区无签名 crate | 包可被改/删而无法发现 | `kiana-audit/src/segment.rs` |
| 保留/隐私 | 没有 tombstone/crypto-shredding/保留矩阵 | 与删除权冲突，或无限增长 | `kiana-audit/src/retention.rs` + 15 |
| 对账/自观察 | 没有 `audit status/verify`、gap、backfill | 断链/丢事件不可见 | `kiana-audit` + CLI |
| 审计包 | WP24 未实现；`scripts/check_work_audit.py` 不存在 | 无法给 CI/用户可校验的包 | `kiana-session/src/work_audit.rs`（P0） |

### 落地阶段

| 阶段 | 范围 | 落点 | 退出条件 |
|---|---|---|---|
| P0（WP24 S4） | `bundleVersion:1` 确定性审计包；只读投影 work doc + session JSONL；8 MiB 有界扫描；原子写/0600/覆盖保护；TUI/CLI 共用 builder | `crates/kiana-session/src/work_audit.rs`（新）、`panel_commands.rs`、`crates/kiana-coding-agent/src/work_cli.rs`、`tests/work_audit.rs`、`tests/fixtures/work_audit_payload.golden` | AC15-19、AC35、AC38 全过；两次导出逐字节一致；不改任何既有格式 |
| P1 | `kiana-audit` crate：事件 schema/注册表、确定性 id、outbox、query、verify 骨架；`kiana-session` 接 `audit_outbox` 与 C0 决策/审批/验收；`kiana audit` CLI | `crates/kiana-audit/`（新）；`crates/kiana-session/src/audit_outbox.rs`；`crates/kiana-coding-agent/src/audit_cli.rs`；`crates/kiana-interactive` 查询面板 | C0 同事务崩溃注入测试；C1 gap 可见；keyset 无重漏；未知事件保留 |
| P2 | 段链/checkpoint/空段证明/外部锚/verify 全量；保留矩阵与 tombstone；usage/cost；trace 绑定；三源对账；投影 replay | `kiana-audit/src/segment.rs`、`retention.rs`、`usage.rs`、`replay.rs`；15/20 接口 | 篡改演练 10/10 检出；保留删除可验证；成本与账单 ≤1% 误差（recorded） |
| P3 | 跨设备 trace、RPC/desktop 查询、SIEM 导出、可选签名（固定版本依赖 + 附录 A） | `kiana-audit`、`kiana-rpc-*`、桌面端 | 跨设备顺序显式 `order_unknown`；签名验证与密钥轮换可用 |

### 同事务与原子写落点

- `Storage::commit` 接受 `&[StorageWrite]`，可在同一批里写 Work doc 与 `audit_outbox`（session-family doc，`version:1`）。这是 P1 的 C0 原子性基础；P0 不依赖它，先只读投影。[R65]
- 若 `DocumentStore` 当前没有暴露批量入口，新增 `commit_batch(&[StorageWrite])` 只改 API，不改磁盘格式；不得为此改 `kiana.work_records` v1、session JSONL 既有键序或任何已落盘格式。
- P0 的 `kiana work audit` 必须用「读文件 + 解析」而不是 `SessionManager::open`，避免打开路径触发迁移/重写；测试断言会话目录文件清单与 hash 前后全等（WP24-AC18）。
- `audit_outbox` relay 使用确定性 `event_id` 幂等；`on_conflict_do_nothing` 语义；`Unknown` 隔离，不重放。

### 明确不做

- 不改写/删除原始会话 JSONL、`kiana.work_records`、证据文件。
- 不把审计事件当 Work 状态权威，不做事件溯源。
- 不新增 `serde_json::to_string|to_vec|to_writer`；所有落盘/协议 JSON 走 `kiana-json`。
- 不升级/新增依赖（P3 签名除外，需固定版本并同步 `ARCHITECTURE.md` 附录 A）。
- 不用 `cargo fmt` 修改文件；只允许 `--check`。
- 不在 P0/P1 做跨设备全局 trace 或分布式共识。

## 验证与评测

### 确定性测试（可证伪；计划测试名在实现时落地）

| 编号 | 场景 | 命令 | 通过判据 |
|---|---|---|---|
| T1 | 同一 Work 连续两次导出 v1 包逐字节一致 | `cargo nextest run -p kiana-session -E 'test(work_audit_bundle_is_deterministic)'` | 两次 stdout 字节相等；`sha256(payload)==digest`；golden 逐字节一致 |
| T2 | 篡改 payload/digest/信封字段 | `cargo nextest run -p kiana-audit -E 'test(bundle_digest_and_envelope_reject_tamper)'` | 每种篡改返回精确错误码；不 panic；合法包通过 |
| T3 | 路径/host/用户名/导出时间不入包 | 同上 crate，`test(bundle_has_no_volatile_fields)` | payload 不含绝对路径、hostname、用户名、当前时间；相对路径或 basename+sha256 |
| T4 | 原子写、0600、覆盖保护、失败无半文件 | `cargo nextest run -p kiana-session -E 'test(work_audit_write_is_atomic)'` | 目标存在 exit 5 且原文件 hash 不变；`--force` 原子替换；目录无 `.tmp*`；Unix 0600 |
| T5 | 8 MiB 有界、只读、损坏行计数 | `cargo nextest run -p kiana-session -E 'test(work_audit_transcript_scan_is_bounded)'` | `bytesRead<=8 MiB`；`truncated/skippedLines` 正确；会话文件 hash/mtime/inode 不变 |
| T6 | header 与 outbox 同事务崩溃注入 | `cargo nextest run -p kiana-session -E 'test(audit_c0_same_commit_atomic)'` | 注入点在 commit 前/后各跑：要么 header+事件都在，要么都不在；不存在 header 已变而 C0 缺失 |
| T7 | 同一 event_id 重复投递 | `cargo nextest run -p kiana-audit -E 'test(audit_append_is_idempotent)'` | 账本只有一条；重复计数可见；payload 不同但 id 相同则报冲突 |
| T8 | 未知事件保留与导出 | `cargo nextest run -p kiana-audit -E 'test(unknown_event_is_preserved)'` | 未知 kind 原样保留、计入 `unknownKinds`、导出含 raw+digest；不丢弃、不解释 |
| T9 | 并发追加下 keyset 不重不漏 | `cargo nextest run -p kiana-audit -E 'test(audit_keyset_pagination_is_stable)'` | 并发写入时遍历所有页，id 集合完整且无重复；cursor 可重放 |
| T10 | 空段/空区间证明 | `cargo nextest run -p kiana-audit -E 'test(empty_segment_is_proven)'` | 空段有 manifest/checkpoint；删除或伪造空段被 verify 发现 |
| T11 | 段链篡改/删除/重排/截断 | `cargo nextest run -p kiana-audit -E 'test(audit_chain_detects_tamper)'` | 每种攻击 `ok=false`，`chain_broken_at` 指向正确段；未篡改段不受影响 |
| T12 | W3C 传播与 trace 缺失 | `cargo nextest run -p kiana-session -E 'test(audit_trace_propagation)'` | 子 Agent/工具事件有 trace/parent；trace 缺失不阻塞；trace_id 不等于 event_id |
| T13 | 缓存/重试成本公式 | `cargo nextest run -p kiana-audit -E 'test(usage_cost_cache_and_retry)'` | `input=100, cache_read=1000, cache_write_5m=200` 等固定样例精确到微美元；unreported 不写 0；attempt 分开 |
| T14 | C0 fail-closed / C2 fail-open | `cargo nextest run -p kiana-session -E 'test(audit_failure_semantics_by_class)'` | 审批/验收/敏感读取/导出写不进时业务失败并返回 typed error；C2 失败不影响业务 |
| T15 | 保留 tombstone 与 crypto-shredding | `cargo nextest run -p kiana-audit -E 'test(retention_tombstone_and_shred)'` | 载荷不可读、元数据与 tombstone 保留、导出标 shredded；原始 JSONL hash 不变 |
| T16 | 三源对账与 UNKNOWN 隔离 | `cargo nextest run -p kiana-session -E 'test(audit_reconciliation_and_unknown)'` | header/journal/session 不一致 → `NeedsManualReconciliation`；UNKNOWN 不重放、可人工处理 |
| T17 | 投影 replay 确定性与执行 replay 零模型调用 | `cargo nextest run -p kiana-audit -E 'test(replay_is_deterministic_and_offline)'` | 同事件+同 projection_version 输出 hash 相同；execution replay 模型调用次数 0；缺输出 → unreplayable |
| T18 | schema/包版本兼容 | `cargo nextest run -p kiana-audit -E 'test(schema_and_bundle_compatibility)'` | v1 字节不变；v2 可读 v1；旧 reader 保留未知事件；字段顺序 golden 稳定 |

**测试纪律**：固定 `TZ=UTC`、`LC_ALL=C`；`KIANA_CONTINUITY_DIR` 指向临时目录；不依赖网络/真实模型；单测 ≤10 s；golden 用 `insta`（`*.snap` 提交，`*.snap.new` 不提交）或 `include_str!`；所有 JSON 断言走 `kiana-json`；崩溃注入用测试钩子，不用 `kill -9` 真实进程（P2 可加 Unix `#[cfg(unix)]` 的子进程测试）。

### 评测指标（目标值是首轮基线后校准的预算，不是已测事实）

| 编号 | 指标 | 定义 | 目标/判据 | 测量方式 |
|---|---|---|---|---|
| M1 | C0 审计完整率 | 注入的 canary C0 事件中被账本记录的比例 | 100%；任何丢失即失败 | 测试/预发注入 canary，按 event_id 对账 |
| M2 | C1 审计完整率 | 注入的 canary C1 事件中被记录或明确 gap 的比例 | ≥99.9% 记录，其余必须 gap 可见；0 静默丢失 | 同上；gap 与 canary 对账 |
| M3 | C0 写入开销 | 同事务 C0 相对无审计提交的 p99 增量 | 首轮基线 +≤10 ms（本地 SSD；按实测校准） | 基准测试 10k 次提交，p50/p99 |
| M4 | 审计查询性能 | 100k 事件账本上 keyset 查询 p99 | ≤100 ms（limit 50，单 Work） | 固定数据生成 + 基准 |
| M5 | 导出/校验性能 | 10k 事件包构建/校验耗时 | 构建 ≤2 s，verify ≤5 s（本地） | `cargo bench`/测试计时 |
| M6 | 篡改检出率 | 预定义篡改（改/删/重排/截断/伪造空段）被 verify 发现的比例 | 100%（10/10） | 篡改演练脚本，记录 `chain_broken_at` |
| M7 | trace 完整率 | 有 work/run/agent/attempt 绑定的审计事件比例 | 100% 核心事件；trace 缺失只标 `trace_missing` | 账本扫描 |
| M8 | 成本归因误差 | recorded usage 的成本 vs provider 账单 | ≤1%；unreported 不得写 0；共享缓存单列 | 对账单 + 固定样例 |
| M9 | 独立验收率/误判完成率 | 有独立 verifier 的验收比例；声称完成但独立测试失败的比例 | 独立验收率上升；误判完成率下降（与 22 模块联合） | 真实任务对照，单 Agent vs PM+Worker |
| M10 | replay 确定性/pass^k | 同输入投影输出 hash 一致率；同一任务 k 次全成功率 | 投影 100% 一致；pass^k 按 22 模块基线提升 | 固定事件集 + 真实任务 trials |

**反作弊/可证伪要求**：

- 每个结论必须能用一条命令复现；不能只给「平均值」而不给样本量、环境和失败数。
- 导出/校验测试使用固定 golden；任何字节变化都必须有 schema 版本或显式迁移说明。
- 篡改演练必须包含「删整段」「改单事件」「重排两段」「伪造空段」「替换 checkpoint」五类；只测「改一个字节」不算。
- 成本评测必须同时报告 token、缓存读写、重试次数、墙钟延迟；只报 token 节省不算。
- replay 测试必须断言模型调用次数为 0；execution replay 只能在沙箱跑，且不写 live 账本。
- 不能拿 Worker 自报成功当验收；M9 必须用独立受控测试或人工抽检。
- 若只有检索/审计性能改善而独立验收率、误判完成率、总成本没有改善，不得宣称 Work 价值被证明。

## 未解决风险

| 风险 | 影响 | 缓解 | 早期信号 |
|---|---|---|---|
| **不可变审计与隐私/删除权冲突（最大风险）** | 合规要求删除，审计要求保留；crypto-shredding 可能因密钥丢失/备份而失效 | 最小元数据 + 按 Work/主体密钥 + tombstone + legal hold + 删除前导出；不承诺「匿名化」；保留矩阵由产品/法务评审 | 删除请求无法在 SLA 内完成；密钥不可用；备份中仍有明文 |
| 本地单机没有 agent 审计先例与开销实测 | C0 同事务、查询、导出、链校验的性能预算只能自定；签名/保留参数缺乏外部依据 | P0 先做只读包；P1 基准校准 M3-M5；开销超标则降级 C1/分段；所有阈值标注「待本地验证」 | C0 p99 超预算；outbox 积压；导出超时 |
| 签名与密钥管理 | 无签名时无法防主机伪造未来链；有签名时密钥丢失/轮换/分发复杂 | v1 不签名，链+checkpoint+外部锚；P3 用固定版本 `ed25519-dalek` 或系统 SSH 签名；密钥轮换事件；不自研 | 外部锚缺失；密钥无法恢复；旧 checkpoint 无法验证 |
| 跨设备/跨进程没有全局顺序 | 多设备事件只能给因果/未知顺序，replay 与查询可能不完整 | 显式 `order: causal|unknown`；按 `caused_by` 拓扑；v1 只单机；跨设备阶段单独设计 | 出现无父事件的跨设备事件；同一 Work 多 writer 冲突 |
| 02 journal 未实现 | P1 的状态事件接入被阻塞，审计可能暂时只能读 work doc 投影 | P0 不依赖 journal；P1 先接 outbox，journal 就绪后双读对账；不把 journal 当唯一来源 | journal 与 header 不一致；revision 缺口 |
| 未知事件/ schema 迁移 | 旧 reader 可能误读新事件；未知事件过多使时间线不可用 | 保留原始字节 + 计数 + 隔离；major 新类型；golden；不静默解析 | `unknownKinds` 持续上升；升级后查询缺字段 |
| 成本归因不公 | 共享缓存、重试、provider 不报 usage 会让 per-Work 成本失真 | recorded/unreported/partial 三态；价格快照；未分配缓存节省单列；不伪造分摊 | unreported 比例上升；账单与账本偏差 >1% |
| 脱敏漏报/误报 | 敏感信息进入账本，或过度脱敏使审计不可用 | 规则版本化 + 测试语料 + 导出二次扫描；漏报标 `redaction_uncertain`；`--require-clean` 拒绝 | 规则命中率下降；人工复核发现遗漏 |
| 失败归因/LLM judge 不可靠 | 审计记录了错误的责任归属，误导恢复/验收 | 记录原始事实与判定者类型；不把 judge verdict 当客观真值；独立测试优先；人工复核 | 归因与人工复核不一致；同一 case 多次判定漂移 |
| 审计查询的访问控制 | 本地文件权限不足，审计本身成为泄露面 | 查询 API 做权限与脱敏；敏感查询 C0 记录；文件 0600/目录权限；桌面端走 RPC 鉴权 | 未授权查询成功；导出含未脱敏字段 |
| 保留成本/增长 | 事件与段无限增长，磁盘与校验成本上升 | 分段 + 冷归档 + 保留矩阵 + 只删载荷不删元数据；容量告警 | 账本增长超预算；verify 超时 |
| 外部锚的信任 | 锚本身可被替换，或用户不配置锚 | 锚存放在账本外；支持文件/git/远端；文档写明「无锚只能证明内部一致」；定期演练 | 锚缺失；锚与账本不一致 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 核查说明：本会话对 48 条引用做了存在性与口径核对，**无 `exists=false`、无 `claim_status=wrong`**；43 条 `accurate`，5 条 `partial` 已按 correction 修正（R7、R26、R33、R40、R56），正文只使用修正后的内容。本地 `reference_project` 的 path:line 引用抽查了 2 条：`reference_project/langfuse/web/src/features/audit-logs/auditLog.ts:389-455` 与 `reference_project/deer-flow/backend/packages/harness/deerflow/runtime/events/producer.py:1-30`、`store/base.py:30-45`，均与正文一致。未核实来源只放附录 A，不支撑任何决策。

| 编号 | 来源 | locator | 状态 |
|---|---|---|---|
| R1 | Langfuse：变更审计 fail-open、读取审计 fail-closed、savepoint 隔离 | `reference_project/langfuse/web/src/features/audit-logs/auditLog.ts:389-455`; `reference_project/langfuse/web/src/ee/features/access-audit-log/server/stageAccessEvent.ts:15-30` | 已核实 |
| R2 | Langfuse：确定性事件 id、ReplacingMergeTree、keyset 分页 | `reference_project/langfuse/packages/shared/src/server/repositories/auditLogs.ts:117-155,464`; `reference_project/langfuse/packages/shared/clickhouse/migrations/canonical/0052_create_audit_logs.up.sql:1-57` | 已核实 |
| R3 | Langfuse：字段截断、actor 快照、resource refs | `reference_project/langfuse/packages/shared/src/domain/auditLogs.ts:10-25,49-76,118-230` | 已核实 |
| R4 | Langfuse 审计文档：不可变、保留、导出、先写后读 | https://langfuse.com/docs/audit-logs | 已核实 |
| R5 | CloudTrail digest 文件结构：每小时、previousDigest、空 logFiles、backfill、RSA | https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-validation-digest-file-structure.html | 已核实 |
| R6 | CloudTrail 完整性校验边界：可发现改/删/伪造，不证明未漏记，关闭断链 | https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-validation-intro.html | 已核实 |
| R7 | Claude Code OTel：cost/token、query_source、cache 分列、prompt.id、event.sequence | https://code.claude.com/docs/en/monitoring-usage | 修正 |
| R8 | Claude Code 遥测：按事件采样、失败批次落盘重试、killswitch | https://code.claude.com/docs/en/monitoring-usage; `reference_project/ClaudeCode/src/services/analytics/firstPartyEventLogger.ts:28-90,323-367`; `reference_project/ClaudeCode/src/services/analytics/firstPartyEventLoggingExporter.ts:200-300,360-440` | 已核实 |
| R9 | Linear Agent Activity：五类活动、服务端校验、ephemeral、六状态推导 | https://linear.app/developers/agent-interaction.md | 已核实 |
| R10 | Mastra：append-only、动作目录、idempotencyKey、4096 截断、record fail-open | `reference_project/mastra/mastracode/factory/src/storage/domains/audit/base.ts:84-148,255-265,334`; `.../domain.ts:183-197,250-263`; `.../actions.ts` | 已核实 |
| R11 | Mastra run-audit：30s stale、usage unreported、2400 JSON 预算 | `reference_project/mastra/mastracode/factory/src/session/run-audit.ts:37-44,65-130,189,224` | 已核实 |
| R12 | open-swe：只记写方法、不记 payload、3s fail-open、store | `reference_project/open-swe/openswe/audit_logs/middleware.py:17-88`; `.../store.py:30-63` | 已核实 |
| R13 | open-swe：写入 `extra=forbid`、读取 `extra=ignore` | `reference_project/open-swe/openswe/audit_logs/models.py:27,38` | 已核实 |
| R14 | inspect_ai EvalLog：version 在前、字段顺序、log_updates、zip 追加 | `reference_project/inspect_ai/src/inspect_ai/log/_log.py:1342-1380,1414`; `.../_file.py:407-470`; `.../_recover/` | 已核实 |
| R15 | DBOS：workflow_status、operation_outputs、workflow_events、rewind 终态 | `reference_project/dbos-transact-py/dbos/_migration.py:320-400`; `.../_sys_db.py:151-230,372-390` | 已核实 |
| R16 | Codex rollout：JSONL 权威、SQLite 派生、1s/30s 回填门、pending 重试、64KB 截断 | `reference_project/codex/codex-rs/rollout/src/policy.rs:16-80,262-280`; `.../recorder.rs:1088-1120,1741-1830`; `.../state_db.rs`; `.../thread-store/src/local/rollout_migration/publish.rs` | 已核实 |
| R17 | deer-flow：UNKNOWN 隔离、host-only authority、seal receipt | `reference_project/deer-flow/backend/packages/harness/deerflow/runtime/events/store/base.py:30-45,87-88`; `.../producer.py:1-30,147-161`; `.../evidence.py:7-12` | 已核实 |
| R18 | deer-flow JSONL：seq 进程内、物理换行、未终止尾部保留 | `reference_project/deer-flow/backend/packages/harness/deerflow/runtime/events/store/jsonl.py:1-80` | 已核实 |
| R19 | Kiana ContextRevision：revision_id 公式、字段、policy v2 | `crates/kiana-session/src/work_context.rs:38,717-810` | 已核实 |
| R20 | Kiana EventFeed：4096/4096、MAX_AHEAD=1024、heartbeat 15s、drop-oldest | `crates/kiana-rpc-print/src/event_feed.rs:16-24,44-63,206-290,403-437,514` | 已核实 |
| R21 | Kiana SEC-01 残余限制：审批快照重算相等、自签自验 | `docs/implementation/kiana-v1/SEC-01-EXECUTION-AUDIT.md:85-93` | 已核实 |
| R22 | ARIES：WAL、LSN、redo 幂等、CLR、fuzzy checkpoint | https://cs.stanford.edu/people/chrismre/cs345/rl/aries.pdf | 已核实 |
| R23 | Transactional outbox：同事务写 outbox、relay 可能重复、消费端幂等 | https://microservices.io/patterns/data/transactional-outbox.html | 已核实 |
| R24 | Kleppmann：Avro/Protobuf/Thrift schema 演进、未知字段、tag/alias | https://martin.kleppmann.com/2012/12/05/schema-evolution-in-avro-protocol-buffers-thrift.html | 已核实 |
| R25 | Dapper：span 树、跨 RPC 传播、按服务采样、带外收集 | https://static.googleusercontent.com/media/research.google.com/en//archive/papers/dapper-2010-1.pdf | 已核实 |
| R26 | Pivot Tracing：happened-before join、baggage、查询端 join | https://sigops.org/s/conferences/sosp/2015/current/2015-Monterey/printable/122-mace.pdf | 修正 |
| R27 | W3C Trace Context：traceparent/tracestate、16 字节 trace-id、8 字节 span-id、可伪造 | https://www.w3.org/TR/trace-context/ | 已核实 |
| R28 | MAST：1600+ 轨迹、14 种失败模式、3 类 | https://arxiv.org/abs/2503.13657 | 已核实 |
| R29 | 失败归因：最佳 53.5% Agent 级、14.2% 步级 | https://arxiv.org/abs/2505.00212 | 已核实 |
| R30 | TRAIL：148 条标注轨迹、最佳 11% | https://arxiv.org/abs/2505.08638 | 已核实 |
| R31 | AgentOps：LLM Agent 可观测性分类 | https://arxiv.org/abs/2411.05285 | 已核实 |
| R32 | PROV-AGENT：统一 provenance、实体/活动/代理 | https://arxiv.org/abs/2508.02866 | 已核实 |
| R33 | in-toto：link metadata、materials/products/byproducts、layout；30 起攻击 | https://www.usenix.org/system/files/sec19-torres-arias.pdf | 修正 |
| R34 | Reproducible builds：相同源码/环境/指令逐位一致；非确定性来源；hash 通常 | https://arxiv.org/abs/2104.06020; https://reproducible-builds.org/docs/definition/ | 已核实 |
| R35 | Crosby & Wallach：history tree、inclusion proof、至少一个不可腐蚀 auditor | https://www.usenix.org/legacy/event/sec09/tech/full_papers/crosby.pdf | 已核实 |
| R36 | RFC 6962：Merkle 树、叶 0x00/内部 0x01、32 字节 root、SCT/STH、inclusion/consistency | https://www.rfc-editor.org/rfc/rfc6962 | 已核实 |
| R37 | AI Agents That Matter：相似准确率成本可差近两个数量级 | https://arxiv.org/abs/2407.01502 | 已核实 |
| R38 | AgentRewardBench：1302 轨迹/3906 标注、最佳 judge 69.8%、约 30% 假阳性 | https://arxiv.org/abs/2504.08942 | 已核实 |
| R39 | τ-bench：pass^k、gpt-4o <50%、retail pass^8 <25% | https://arxiv.org/abs/2406.12045 | 已核实 |
| R40 | AgentSight：eBPF 边界追踪；userspace daemon 6000 行 Rust/C + 3000 行 TS | https://arxiv.org/abs/2508.02736 | 修正 |
| R41 | open-swe store：append-only、keyset `(request_time,id)` | `reference_project/open-swe/openswe/audit_logs/store.py:34-39,61-65` | 已核实 |
| R42 | Kiana ContentCapture：默认关闭，仅 `"true"` 开启 | `crates/kiana-telemetry/src/capture.rs:17-57` | 已核实 |
| R43 | Dapper 开销数据：1/1 +16.3%、1/16 +2.12%、1/1024 −0.20%、426 B/span、daemon ≤0.3% 核 | https://static.googleusercontent.com/media/research.google.com/en//archive/papers/dapper-2010-1.pdf; `/tmp/research_pdfs/dapper/dapper.txt:409-441` | 已核实 |
| R44 | OTel sampling：代表性子集、1% 也可「代表」、head 不能保证错误 trace、tail 运维代价 | https://opentelemetry.io/docs/concepts/sampling/ | 已核实 |
| R45 | Kubernetes audit：batch buffer 10000 溢出丢、throttle qps10/burst15、blocking/blocking-strict；open-swe 3s 吞失败 | https://kubernetes.io/docs/tasks/debug/debug-cluster/audit/; `reference_project/open-swe/openswe/audit_logs/store.py:34-41` | 已核实 |
| R46 | 双写问题与 outbox；Kiana work_store 提交路径、WORK-DOMAIN header 权威 | https://microservices.io/patterns/data/transactional-outbox.html; `crates/kiana-session/src/subagent/work_store.rs:8-40`; `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:65` | 已核实 |
| R47 | Fowler Event Sourcing：重放慢、外部副作用、代码版本问题 | https://martinfowler.com/eaaDev/EventSourcing.html | 已核实 |
| R48 | 墙钟/trace 不能做全序：W3C 可伪造；Spanner ε 1–7ms、poll 30s、漂移 200µs/s；open-swe `(request_time,id)` | https://www.w3.org/TR/trace-context/; `/tmp/research_pdfs/spanner/spanner.txt:275-300`; `reference_project/open-swe/openswe/audit_logs/store.py:63-65` | 已核实 |
| R49 | Thinking Machines：1000 次 greedy 80 种 completion、前 102 token 相同、第 103 分叉、batch-invariant 1000/1000、26s/55s/42s | https://thinkingmachines.ai/blog/defeating-nondeterminism-in-llm-inference | 已核实 |
| R50 | Huang et al.：无外部反馈的自我纠错失败、性能有时下降 | https://arxiv.org/abs/2310.01798 | 已核实 |
| R51 | MT-Bench/Chatbot Arena：position/verbosity/self-enhancement 偏差、3K expert votes/30K conversations、GPT-4 >80% 一致 | https://arxiv.org/abs/2306.05685 | 已核实 |
| R52 | SLSA v1.0 provenance：subject、buildType、external/internal parameters、resolvedDependencies、builder.id、invocationId、时间、byproducts；L3 完整 | https://slsa.dev/spec/v1.0/provenance | 已核实 |
| R53 | RFC 8785 JCS：UTF-16 键序、IEEE-754、无时间戳类型、无 Unicode normalization | https://www.rfc-editor.org/rfc/rfc8785.html | 已核实 |
| R54 | EPRS：加密仍是个人数据、盐化 hash 非匿名、DLT 无法保证删除；OpenAI 2023-03-20 事故 1.2% Plus、约 9 小时、字段 | https://www.europarl.europa.eu/RegData/etudes/STUD/2019/634445/EPRS_STU(2019)634445_EN.pdf; https://openai.com/index/march-20-chatgpt-outage/ | 已核实 |
| R55 | Anthropic 缓存：5m 写 1.25x、1h 写 2x、read 0.1x、total=input+cache_creation+cache_read、默认 5m；AWS 五层 3 次重试 243x | https://platform.claude.com/docs/en/build-with-claude/prompt-caching; https://builder.aws.com/content/3EumjoZascWd1oZiEgL8ORlv3qE/timeouts-retries-and-backoff-with-jitter | 已核实 |
| R56 | RFC 9413：作者 M. Thomson & D. Schinazi；容忍意外输入掩盖问题、缺陷固化；原文用 entrenched，不含 ossification | https://www.rfc-editor.org/rfc/rfc9413.html | 修正 |
| R57 | Concord：46.4% 更少 token；stale retrieval 15/17、13/17、+88.2pp/+76.5pp；TVCache 70% 命中、6.9x 中位 | https://arxiv.org/abs/2610.05281; https://arxiv.org/abs/2605.14478; https://arxiv.org/abs/2602.10986 | 已核实 |
| R58 | Scaling agents：+80.8% 到 −70.0%、260 配置/6 benchmark/5 架构/3 LLM family、central verification | https://arxiv.org/abs/2512.08296 | 已核实 |
| R59 | Beyond Token Savings：近 35,000 次运行、三分之一 token 但 Terminal-Bench（Qwen）慢 20–80% | https://arxiv.org/abs/2609.32961 | 已核实 |
| R60 | Kiana work_store / WORK-DOMAIN：`kiana.work_records`、WorkChange/commit、`kiana.work.commit`、header 唯一权威 | `crates/kiana-session/src/subagent/work_store.rs:8-40,765,1298-1310,1852-1862,1929`; `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:65` | 已核实 |
| R61 | 模块 02 设计：header 单一权威、同事务 journal、journal 不领先、三源对账、事件非权威 | `/tmp/kplan/work-design/modules/02-work-ledger.md:148-192` | 已核实 |
| R62 | 模块 15 设计：证据保留 PINNED→RETIRING→DELETING→COLLECTED、tombstone、导出、EvidenceVerdict/ReceiptVerdict 边界 | `/tmp/kplan/work-design/modules/15-receipt-evidence.md`（D9/D10/接口表） | 已核实 |
| R63 | WP24 计划：v1 信封、AC15-19、AC35、AC38、原子写/0600/8 MiB/golden | `/tmp/kplan/plan/WP24-work-productization.md:76-100,175-230,270-310` | 已核实 |
| R64 | Kiana telemetry：W3C traceparent/tracestate、bash 子进程注入、capture 默认关闭 | `crates/kiana-telemetry/src/w3c.rs`; `crates/kiana-telemetry/src/capture.rs:17-57`; `crates/kiana-telemetry/src/builtin_tools.rs:62-65`; `crates/kiana-telemetry/src/accessors.rs:224-229` | 已核实 |
| R65 | Kiana durable：`Storage::commit(&[StorageWrite], adopt, context)` 批量原子、`Tx`、`Session::commit`、`DocTarget` | `crates/kiana-durable/src/types.rs:3657-3945`; `crates/kiana-durable/src/session/session.rs:960-1060` | 已核实 |
| R66 | Kiana 权限审计：`<session>.audit.jsonl`、best-effort、锁跳过、脱敏摘要、sync_data、「审计是观察面」 | `crates/kiana-session/src/permission_audit.rs:1-45` | 已核实 |
| R67 | 相邻模块接口：18 trust-boundary、19 approval-center、20 recovery-failure、22 eval-and-gates | `/tmp/kplan/work-design/modules/18-trust-boundary.md`; `19-approval-center.md`; `20-recovery-failure.md`; `22-eval-and-gates.md` | 已核实 |

**修正口径（正文只使用以下修正后的内容）**：

1. **R7**：`request_id` 并非每条事件都有，只在响应带 request-id 头时出现在 api_request/api_error/api_refusal/assistant_response/api_response_body/tool_result/tool_decision；`client_request_id` 仅 api_request/api_error 且仅第一方 API；`event.sequence` 按 Claude Code 进程计数。cost/token 每次 API 请求后递增、`query_source` 五值、cacheCreation 合并 5m/1h 等主体成立。
2. **R26**：Rename 的 pivot-enabled 为 0.2%；0.6% 是 Baggage–1 Tuple 的 Create 列（Rename 该行 0.8%；Rename 各行 0.2/0.8/4.1/5.5%）；137 B 是 Q7 每请求携带 4 个 tuple 的字节数（约 34 B/tuple），不是每 tuple。
3. **R33**：83%–100% 是「可覆盖的历史供应链攻击比例」，不是检测率；正文按「可覆盖约 83%–100% 的历史供应链攻击」使用。
4. **R40**：userspace daemon 约 6000 行 Rust/C，另加 3000 行 TypeScript 前端，未拆分 Rust/C；摘要「<3%」是措辞，实测三工作流平均 2.9%（3.4/4.9/0.4），两项超过 3%；未发现第三方独立复现。
5. **R56**：作者是 M. Thomson & D. Schinazi，David Thaler 仅在致谢；RFC 全文不含 “ossification”，原文用 “entrenched”；引文内容本身准确。

### 附录 A：未核实来源（不支撑任何决策）

| 编号 | 来源 | locator/状态 | 为什么不能用 |
|---|---|---|---|
| U1 | Bazel Skyframe | https://bazel.build/reference/skyframe；未核实 | 只作为依赖/失效机制的背景，不作为审计设计依据 |
| U2 | The Complexity Trap | https://arxiv.org/abs/2508.21433；未核实 | 与上下文压缩有关，与本模块审计机制无直接关系 |
| U3 | Semantic Context Handoff | 未取得可核对原文；未核实 | 无 locator，不引用 |
| U4 | rustc incremental compilation | 未核实 | 只与构建缓存类比，不能支撑审计结论 |
| U5 | TRACE（arXiv 2609.33517） | 未核实；调研记录指出它是「temporal memory admission」，不是审计 trace | 主题不符，排除 |
| U6 | OTel GenAI semantic conventions | 未核实 | 可能影响事件字段命名，但本会话未核对，不能作依据 |
| U7 | Build Systems à la Carte | 未核实 | 构建系统理论，与本模块无直接证据关系 |
| U8 | continuous forgetting / machine unlearning | 未核实 | 与 crypto-shredding 相关但未核对，不能支撑删除权方案 |
| U9 | 法务保留期默认值（各司法辖区） | 未核实 | 保留矩阵的具体年限需法务评审，本文只给产品默认 |
| U10 | crypto-shredding 实验/标准 | 未核实 | 未找到可核对的一手实验；D12 只把它作为工程手段并标注风险 |
