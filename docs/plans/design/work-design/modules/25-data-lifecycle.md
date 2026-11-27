# 25 跨存储数据生命周期与迁移

> 定位：本模块不是某一个存储的字段设计，而是 Kiana 所有持久化数据的「宪法层」——登记谁在什么版本、迁移怎样可续跑、备份怎样可验证、删除怎样可解释、磁盘满了先牺牲谁。它是新增模块（origin: new），不替代任何存储的 owner；它只提供跨存储的版本门、编排、审计与回收机制。
>
> 一句话：**单看任何一个存储，它的生命周期由 owner 模块决定；把全部存储放在同一个数据根里看，它们的版本组合、迁移顺序、备份一致性、删除顺序和空间分配必须由一个地方统一拍板，否则「可持续的 Work」会在某次升级、某次磁盘满或某次误删中悄悄断掉。**

## 职责与边界

### 负责

| 能力 | 具体内容 |
|---|---|
| 跨存储 schema 注册表 | 每个存储的 `kind`、版本、`min_readable`、兼容模式（BACKWARD / BACKWARD_TRANSITIVE / FULL / FORWARD / NONE）、class（权威 / 派生 / 临时 / 配置）、owner 模块、升级顺序、降级策略，全部登记在一张代码内静态表中 |
| 兼容矩阵 | 用命名的 `StorageEpoch`（一组存储版本的有序向量）表达「这个二进制能开哪些数据根」，不在运行时维护 N×M 组合；权威存储遇到陌生/更新的版本 fail-closed，派生存储允许 tolerate-newer 后重建 |
| 迁移编排 | `plan / apply / resume / status`；持久迁移日志、写屏障、每步幂等、部分失败可诊断、前向修复；不承诺跨存储原子回滚 |
| 跨存储引用完整性 | 只允许稳定身份（`work_uid`）、内容摘要（`sha256:`）与 `session_id`（仅归属线索）作为引用；引用诊断、悬挂 tombstone、删除逆序 |
| 备份 / 恢复 | 自描述、逐对象校验的快照集；恢复前校验、恢复时保留现场、恢复后对账外部副作用；强制 restore drill |
| 损坏检测 / 隔离 / 修复 | 结构校验、版本校验、校验和、SQLite integrity check；隔离而非覆盖；派生重建、权威从备份或日志恢复、禁止「损坏当空」 |
| 保留 / GC 协调 | `retain_until` + `legal_hold` 双字段；pin 根闭包；`mark → grace → collect`；永久 tombstone；删除后仍可解释历史验收 |
| 配额 / 低空间降级 | 数据根水位（soft/high/critical + inode）、每存储预算、迁移与备份预留、slowdown 与 WriteRefused 的类型化区分 |

### 不负责（明确交出去）

| 交出去的事 | 归谁 |
|---|---|
| 单个存储的字段语义、状态机、业务保留期（例如 Accepted 证据 pin 多久） | `work-ledger`（02）、`receipt-evidence`（15）、`acceptance-gate`（16）、`memory-rag`、`audit-trace` |
| 运行时崩溃恢复、在途 Run 对账、悬挂工具调用修复 | `recovery-failure`（20） |
| 业务上「这个 Work 能不能删、删了之后身份怎么延续」 | `identity-continuity`（规划中）与 02 |
| 什么算完成、验收证据如何校验 | `acceptance-gate`（16） |
| 审计事件导出格式、外部 SIEM、不可否认锚定 | `audit-trace`（规划中） |
| 会话内容如何压缩、哪些进入上下文 | `context-compiler`（12）、`conversation-focus`（03） |
| workspace 文件、Git 仓库本身的版本与备份 | `workspace-environment`（14） |

### 三条边界（硬规则）

1. **注册表只登记「版本与兼容」，不登记字段含义。** 字段语义、默认值、状态转移仍由 owner 模块定义；本模块不替 02 决定 header 长什么样，也不替 15 决定证据 pin 多久。
2. **迁移不制造第二个状态权威。** 迁移只改存储格式与版本戳，不改业务状态；迁移期间写屏障冻结写入，但不替任何 owner 决定「现在应该是什么状态」。
3. **GC 只回收「没有 pin 根可达」的对象，不自行发明业务保留期。** 删除权由 owner 模块判定，本模块负责执行顺序、tombstone 与解释；任何「时间到就删」都必须先有 owner 注册的保留策略。

### 受管存储清单（现状盘点）

| 存储 | 位置 / 形态 | 当前版本 | class | owner |
|---|---|---|---|---|
| Work 账本 | `kiana-durable` JSONL 文档 `kiana.work_records`，每会话一个 store | `DocDefinition` version 1，payload `version: 2`（[5]） | 权威 | 02 |
| 后台任务 | JSONL 文档 `kiana.background_tasks` | DocDefinition 1，`BackgroundTaskRecord.version = 1`（[7]） | 权威 | 08 / background |
| 会话文件 | `<agent_dir>/sessions/**/*.jsonl` | `CURRENT_SESSION_VERSION = 3.0`（[10]） | 权威 | 会话/03 |
| 证据 | 现状内联于 `WorkResult.evidence`；15 设计为内容寻址存储 | 无独立版本（待建） | 权威 | 15 |
| 验收记录 | Work 账本 / 审计事件 | 绑定 `evidence_digest + criteria_hash` | 权威 | 16 |
| 记忆 | `~/.kiana/memory`：`MEMORY.md`、`topics/*.md`、summary、tombstone、extraction state | 4 个独立 `FORMAT_VERSION = 1`（[11]） | 权威（用户数据） | memory-rag |
| 配置 / 凭据 | `<agent_dir>/{settings,keybindings,models,auth,mcp-auth}.json`、workspace trust | 无统一版本字段（[15]） | 配置 | kiana-config / 18 |
| Agent 写账本 | workspace 内 checkpoint ledger JSON | `LedgerFile.version = 1`（[6]） | 权威（checkpoint 用） | checkpoint |
| 执行 / checkpoint / continuity 状态 | `<agent_dir>/continuity/{executions,checkpoints,background,work}` | 目录内各自定义 | 混合：活跃期权威、关闭后派生 | 08 / 20 |
| 遥测 / 事件 | telemetry、event buffer | 各自定义 | 派生 / 临时 | telemetry / audit |

本模块引入四个术语，后文固定使用：

- **managed root（数据根）**：一个逻辑根，当前包括全局 `agent_dir`（默认 `~/.kiana/agent`）与 `memory_root`（默认 `~/.kiana/memory`）（[15]），以及 trust store 登记过的 workspace 根。每个 root 有自己的 `meta/`、自己的 epoch、自己的迁移锁；跨 root 不承诺原子性。
- **store（存储）**：上表一行，是版本与迁移的最小单位。
- **object（对象）**：可被引用与回收的最小单位（一个 Work header、一个证据 blob、一个 session 文件、一条 memory 条目、一个 backup 对象）。
- **reference（引用）**：对象之间的有向边，只允许 `work_uid`、`sha256:` digest、`session_id`（归属线索）三种形式。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

用户在设计想法总览中没有直接谈「跨存储迁移」「磁盘配额」「legal hold」。本模块的大部分机制是从用户已经明确的产品要求推导出来的**调研新增**，必须按 D1–D10 被证伪，不能冒充用户已拍板的需求。

| 想法 | 出处 | 归属 | 在本模块的落点 |
|---|---|---|---|
| 通用 Agent 要在多个任务之间反复切换，光靠聊天上下文和记忆撑不住，目标是成熟产品 | 用户明确（11-08「多任务问题」，《设计想法总览》§1） | 用户 | 数据必须跨天、跨重启、跨升级存在；D1/D2/D4 的存在理由 |
| 用户体感始终是同一个助手，系统内部围绕可持续的 Work 组织 | 用户明确（11-08、11-25 dot 对话，§1） | 用户 | 恢复与迁移不得重编号身份；D4 身份保持、D5 tombstone 解释 |
| 事实复用要又准又快，借助版本控制或同类机制，让上下文拿到正确、及时的事实 | 用户明确（11-25 dot 对话，§1） | 用户 | 版本戳、epoch、引用 revision；D1/D3 |
| 不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用；旧规格与实际入口是否接通要单独验证 | 用户明确（11-16/17 dot 对话，§1；§5 第 6 条） | 用户 | 备份/迁移必须用真实入口演练，不以「有机制」代替「可恢复」；D4 |
| 先做单 PM 单 Worker、预算与权限受控，验证 A→B→A、压缩后两个模型请求、后台迟到和重启恢复 | 用户明确（历史规格与建议，§4 第 5 条） | 用户 | 重启恢复之外的存储故障（损坏、磁盘满）也属于产品可靠性；D6/D7 |
| 提交不等于接受；旧 Run 晚到作为历史保存，不覆盖当前状态 | 用户明确（§4 第 3 条；历史 V1.1 裁决） | 用户 | 删除后历史验收仍要可解释；D5 |
| 评测要用同一个 DeepSeek、相同仓库快照、相同验收做对照；先本地确定性测试，再测真实任务 | 用户明确（§6） | 用户 | 本模块验证以确定性故障注入为主，不拿「跑通一次」当证明；见「验证与评测」 |
| 单一跨存储注册表与 `StorageEpoch` 兼容集；权威 fail-closed、派生 tolerate-newer | 调研新增（回答「版本组合爆炸」） | 调研 | D1 |
| 迁移 = 规划/执行分离 + 持久 journal + 写屏障 + 每步幂等，只前向修复 | 调研新增（回答「可重入、可恢复、部分失败」） | 调研 | D2 |
| 引用完整性用命名引用 + 诊断 + 删除逆序，不用外键或 2PC | 调研新增 | 调研 | D3 |
| 备份 = 自描述快照集 + 逐对象 sha256 + 强制演练 + 身份保持 + 外部副作用对账 | 调研新增（回答「备份额度与恢复」） | 调研 | D4 |
| 保留 = `retain_until` + `legal_hold` 双字段 + pin 根闭包 + 永久 tombstone | 调研新增（回答「GC 与审计/删除权冲突」） | 调研 | D5 |
| 配额 = 分级水位 + 每存储预算 + 迁移预留；关键存储拒绝写，派生先牺牲 | 调研新增（回答「磁盘满先牺牲谁」） | 调研 | D6 |
| 损坏 = 检测 → 隔离 → 重建/人工；永不「损坏当空」 | 调研新增 | 调研 | D7 |
| 迁移日志 / 版本戳落在 `meta/`，fsync 文件与父目录 | 调研新增 | 调研 | D8 |
| 备份默认排除凭据；恢复默认不动凭据 | 调研新增（安全边界） | 调研 | D10 |

**说明：** 表中「调研新增」的每一条都对应一个可被证伪的机制（见各 D 的「反面证据与应对」与「验证与评测」）。如果实测证明某条机制在 Kiana 规模下成本大于收益，应删除该机制而不是降低正确性目标。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Confluent Schema Registry | 兼容模式默认 `BACKWARD` 且非传递；稀疏版本要 `BACKWARD_TRANSITIVE`；升级顺序由兼容方向决定（BACKWARD 时先升级消费者） | 兼容性必须显式声明方向与传递性；默认不能假设「能读上一个版本」就「能读所有旧版本」 | 它是集中式网络服务，按 subject 管 schema；Kiana 是单机多存储，没有运行时 schema 服务，且旧二进制必须按契约拒绝新数据（MIGRATION-AND-COMPATIBILITY §2） |
| Kubernetes CRD versioning | 每个 CRD 有 `served` / `storage` 版本，`status.storedVersions` 记录写过盘的历史版本；同一时刻只有一个 storage 版本；跨版本转换由 webhook 负责 | 「已服务版本」「存储版本」「磁盘上出现过的版本」三者分离；升级前必须确认没有旧版本对象残留 | 它假设有 apiserver 统一做转换；Kiana 没有中心转换层，迁移必须离线/写屏障；CRD 也没有备份、配额、GC |
| Cognee（本地参考实现） | 迁移按 slug 组成不可变 revision 链，单一 head；每数据集存 stamp；全局迁移锁；import manifest 记录 stamp 以支持回滚；`pending_migrations` 对「stored revision 不认识」的情况返回空列表并只打 WARNING | 单一 head、每数据集 stamp、全局锁、manifest 回滚 | **「未知 revision 只警告不报错」正是我们要避免的**：升级链被改名/损坏时会静默禁用迁移；Kiana 的权威存储必须 fail-closed，只有派生存储允许 tolerate-newer 后重建 |
| DBOS（本地参考实现） | 双迁移表（系统表 + 用户表）、advisory lock、拿到锁后重新读版本、只对派生存储容忍更新版本；系统迁移从 `SHARED_MIGRATION_BASE = 100` 起步 | 锁后重读版本防 TOCTOU；权威/派生分级容忍；系统与用户迁移分区 | 它假设 PostgreSQL 事务与单个数据库；Kiana 跨 JSONL 文档、SQLite、纯文件，没有跨存储事务；advisory lock 也只有单库语义 |
| Codex（本地参考实现） | 迁移器按 store 注册、`ignore_missing`、已知版本校验和；回填用 watermark + lease + 指纹跳过；派生索引读时修复；单个 SQLite 损坏时只隔离该库及 sidecar 并重建 | 每存储独立迁移器、校验和、watermark/lease、损坏隔离粒度 | Codex 主要面向单机 SQLite 运行时库；它的「读时修复」只适用于派生索引，不能套到 Work 账本这种权威数据 |
| Langfuse（本地参考实现） | 后台迁移行状态机；15 秒心跳、60 秒租约；`envGate` 让迁移先「休眠上船」再由运维开闸；删除顺序是外部字节先删（可重试），指针最后删 | 状态机 + 租约防多 worker 并发；dormant migration；删除顺序与重试方向 | 它是多 worker、多租户服务；Kiana 单机单用户不需要 worker 租约，但需要「同一时刻只允许一个迁移者」的单锁；它的级联删除无上界，是反例 |
| Mastra（本地参考实现） | 类型化 retention（`30d`/`12h`/毫秒），未设置 = 永久；按 anchor 时间列判断；`batchSize` 默认 1000；文档明确 `prune()` 只删行、不回收磁盘 | 保留策略类型化、anchor 明确、分批删除；「未设置 = 永久」是安全默认 | 它只有「时间到就删」一个维度，没有 legal hold、没有删除权解释、没有跨存储根闭包；`prune` 不回收磁盘必须由 VACUUM/compact 补上 |
| Temporal | Archival 是实验性能力；异步归档，最多 5 分钟重叠；读侧去重键必须包含 `(work_uid, run_id, revision)` | 归档不是备份；异步归档会重叠，读侧必须能去重 | 把「归档」当迁移安全网是错的：它异步、实验性、且有重叠窗口；Kiana 不用它作为备份或回滚依据 |
| AWS S3 Object Lock | 每个对象版本可同时有 retention（until date）与 legal hold；compliance 模式不可缩短；简单 DELETE 只产生 delete marker 并返回 200；对锁定版本做版本级 DELETE 返回 403 | 两字段模型；删除标记与物理删除分离；「保留只能延长」 | Kiana 是本地文件系统，没有服务端强制；delete marker 语义要由本模块自己实现；也不能把「对象锁定」当成加密擦除 |
| Kafka log compaction / tombstones | tombstone 记录保留 `delete.retention.ms = 86400000`（24h），日志保留 `retention.ms = 604800000`（7d）、`retention.bytes = -1`、`min.cleanable.dirty.ratio = 0.5` | 删除是显式记录且比数据多活一段时间；清理有阈值与比率 | Kafka 的清理是分区日志级的；Kiana 需要对象级 tombstone 与跨存储引用图；不能直接把 24h/7d 当默认值 |
| Git gc | 默认只 prune 两周前的不可达对象；外部保存的 hash 字符串不算 ref，必须 `gc.recentObjectsHook` 或显式 ref 才能保住；`gc` 有 `--prune=now` 等危险开关 | 「可回收」必须由显式根决定；hash 不是根；宽限期是安全阀 | Git 的对象图是内容寻址且有 packfile；Kiana 的引用是业务关系，必须自己维护 pin 根；不能假设「有 digest 就能防 GC」 |
| Nix | store path 由内容哈希寻址；generation 链接是 GC 根；`nix-collect-garbage` 只删不可达路径；没有「显式删除单个 store path」的一等操作 | 内容寻址 + generation 根 + 根闭包回收 | Nix 的根是代际链接，业务语义弱；Kiana 需要 Work/验收/legal hold 多类根，且删除权要能解释 |
| restic | `forget`（标记）与 `prune`（回收）分离；`--max-unused 5%`；prune 会锁仓库；prune 后建议 `check` | 标记与回收分离；回收前加锁；回收后校验；保留少量未使用空间 | restic 面向备份仓库，不处理业务对象与 legal hold；它的保留策略是快照级，不是 Work 级 |
| RFC 9162（Certificate Transparency v2） | 2021 年发布（Experimental，Obsoletes RFC 6962）；叶/节点哈希有 0x00/0x01 域分离；MMD；一致性证明长度 ≤ ⌈log2 n⌉ + 1 | 追加日志 + hash 链 + 可验证一致性；域分离防混淆 | 完整 Merkle 树与一致性证明对本地迁移日志过重；Kiana 只借「行 hash 链 + 序号」的轻量机制，不宣称实现 CT |
| F1 在线 schema 变更（Rae et al., SIGMOD 2013） | 约 1500 台服务器、5 个数据中心、约 10 周内 19 次 schema 变更；不涉及 reorganization 的变更约 10–20 分钟；报告查询延迟 p50 +3.5% / p99 +4.5%，写路径 p50 +67.3% / p90 +23.9% / p99 +11.5% 的延迟影响 | expand → migrate → contract 在大规模生产可行；写路径代价不可忽略，迁移要限速 | 它是 Google 的 shared-database 场景，有中心 schema 服务与异步变更；Kiana 不能假设有全局时钟或后台调度器，且写放大应更保守 |
| Sagas（Garcia-Molina & Salem, SIGMOD 1987）与 microservices.io | 每个子事务有补偿动作；没有自动回滚，也没有隔离；补偿是语义动作，不是物理回滚 | 长事务拆步 + 显式补偿 + 幂等 | 不能承诺「全有或全无」；补偿可能失败，也可能覆盖用户新数据；Kiana 的「补偿」主要是前向修复与从快照恢复 |
| Transactional outbox（microservices.io） | 业务数据与待发消息在同一本地事务写入；relay 至少一次投递；消费者幂等；开发者可能忘记发布 | 外部副作用与本地状态分离；至少一次 + 幂等；outbox 要有人扫 | 本地产品没有独立 relay 服务；Kiana 用 effect log + 恢复时对账，不引入消息中间件 |
| GitLab 2017-01-31 事故 | 约 300GB 数据被删、约 18 小时停机；四种恢复手段中只有一种可用；备份「静默失败」而非成功；可用快照约 6 小时前；约 5000 projects、5000 comments、700 账户受影响；丢失窗口约 17:20–23:30 UTC | 备份存在 ≠ 可恢复；必须演练；失败必须可见 | 不能引用「五种备份方式」的错误说法；Kiana 的 restore drill 必须验证到对象级，而不是只看备份任务退出码 |
| PostgreSQL / RocksDB / Kubernetes 的磁盘压力实践 | PostgreSQL：数据盘满时写入报错，WAL 盘满可能导致 PANIC/关机；RocksDB：slowdown 约 1ms/次、stop 可无限期，`no_slowdown` 返回 `Status::Incomplete`；Kubernetes：nodefs 可用 <10%、imagefs <15%、inode <5% 触发驱逐，grace 0s | 水位分级；slowdown 与拒绝写区分；journal/WAL 要有独立预留；inode 也要监控 | Kubernetes 的 0s grace 对交互式产品过于激进；RocksDB 的无限期 stop 会冻住用户；Kiana 必须给可见的降级与可操作提示 |

## 研究证据（支持 / 反面，分开列）

### 支持

- **在线 schema 变更可以做到不中断服务，但写路径有真实代价。** F1 报告 1500 台服务器、5 个数据中心、约 10 周 19 次变更，不涉及 reorganization 的变更约 10–20 分钟；查询 p50 +3.5% / p99 +4.5%，写路径 p50 +67.3% / p90 +23.9% / p99 +11.5% [33]。→ 迁移必须显式限速、可暂停、可观测；不能假设「迁移不影响用户」。
- **兼容性默认值会骗人。** Confluent 的默认 `BACKWARD` 只保证能读上一个版本，不保证读更早的稀疏版本；要 `BACKWARD_TRANSITIVE` 才能覆盖全部历史 [19]。→ 每个存储必须声明传递性；Kiana 的 Work 账本有 v1/v2 并存窗口，必须按传递性测试。
- **「已服务版本」与「磁盘上出现过的版本」是两回事。** Kubernetes CRD 用 `served` / `storage` / `storedVersions` 三者分离，升级前要确认没有旧版本对象残留 [20]。→ 迁移前必须扫描全部数据根并生成版本清单，而不是只看当前二进制能写什么。
- **单一 head + stamp + 全局锁 + manifest 是可行的迁移模型。** Cognee 用不可变 slug revision、单 head、每数据集 stamp、全局迁移锁，并在 import manifest 中记录 stamp 以支持回滚 [21]。→ D2 的 journal + stamp + 单锁是工程上可落地的，不是理论空想。
- **锁后重读版本 + 权威/派生分级容忍可以防 TOCTOU。** DBOS 的双迁移表、advisory lock、重读版本，以及只对派生存储容忍更新版本 [22]。→ D1 的「权威 fail-closed、派生 tolerate-newer」有直接先例。
- **已知版本校验和 + 每存储迁移器 + watermark/lease 是成熟组合。** Codex 的迁移器按 store 注册、`ignore_missing`、已知版本校验和；回填用 watermark + lease + 指纹跳过；派生索引读时修复 [23]。→ D2/D7 的「可续跑 + 只重建派生」有实现先例。
- **后台迁移需要租约与状态机，而不是一个 while 循环。** Langfuse 的迁移行状态机、15 秒心跳、60 秒租约、`envGate` [24]。→ 单机也需要「谁在迁移」的显式状态与超时接管。
- **保留策略必须区分「未设置」与「已到期」，且 prune 不等于回收磁盘。** Mastra 的 retention 类型、未设置 = 永久、anchor 时间、`prune()` 只删行不回收磁盘 [25]。→ D5 的「未设置 = 不自动删除」与 D6 的 compact 必须分开。
- **删除是显式记录，且要比数据多活一段。** Kafka tombstone 的 `delete.retention.ms = 86400000`、`retention.ms = 604800000`、`min.cleanable.dirty.ratio = 0.5` [28]。→ D3/D5 的 tombstone 与宽限期有直接机制参照。
- **「可回收」必须由显式根决定，hash 不是根。** Git gc 默认只 prune 两周前不可达对象，外部保存的 hash 不算 ref，必须 `gc.recentObjectsHook` 或显式 ref [29]；Nix 用 generation 链接作为 GC 根 [30]。→ D5 的 pin 根闭包不是可选优化，而是正确性前提。
- **标记与回收分离、回收后校验。** restic 的 `forget` / `prune` 分离、`--max-unused 5%`、prune 锁仓库、之后 `check` [31]。→ D5 的 `mark → grace → collect` 与 D4 的 verify 直接对应。
- **追加日志可以用 hash 链证明完整性。** RFC 9162 的叶/节点域分离（0x00/0x01）、MMD、一致性证明长度上界 [32]。→ D8 只借轻量 hash 链，不实现完整 Merkle 树；参考的是「域分离 + 链式校验」思想。
- **端到端校验和与冗余是检测静默损坏的前提。** ZFS 对数据与元数据做校验和，元数据默认 3 份、数据 1 份 [36]；FAST'08 在约 153 万块盘、41 个月里发现超过 40 万次校验和不匹配，RAID 重建期间约 8% 的盘出现不匹配，近线盘约 10 倍于企业盘 [34]。→ D7 必须做校验和；单副本只能检测不能修复，必须配 D4 的备份。
- **活跃数据库不能靠复制文件备份。** SQLite 官方文档给出 WAL 相关缺陷（3.7.0–3.51.2，3.51.3 修复）、secondary journal 问题（3.35.0→3.37.2）与 `sqlite3_rsync`（3.47.0+），并明确要用 backup API / `VACUUM INTO` / `sqlite3_rsync` 做在线备份 [35]。→ D4 禁止 `cp` 活跃 SQLite。
- **文件持久性需要 fsync 文件与父目录。** 「Files are hard」（2015-12-13）与 fsyncgate 的经验：rename 之前要 fsync 文件，rename 之后要 fsync 父目录；PostgreSQL 长期错误处理 fsync 失败，12 起直接 PANIC [41][42]；ext4 delayed allocation 在崩溃后可能留下 0 字节文件 [43]。→ D8 的写入顺序与 D7 的「损坏当空」禁令有直接依据。
- **磁盘压力要分级，且 journal 与数据不能共用同一份可牺牲空间。** PostgreSQL 文档说明数据盘满与 WAL 盘满的行为不对称，后者可能导致 PANIC/关机 [37]；Kubernetes 以 nodefs/imagefs/inode 多阈值驱逐 [38]；RocksDB 用 slowdown/stop 区分压力 [39]；Kafka KIP-112 记录过单块盘写满拖倒 broker [28]。→ D6 的分级水位、inode 监控、迁移预留与「关键存储拒绝写」不是过度设计。
- **备份必须演练。** GitLab 2017 事故中四种恢复手段只有一种可用，备份静默失败 [40]。→ D4 的 verify + 定期 restore drill 是发布门禁，不是运维建议。
- **crash-only 设计适合迁移。** Crash-Only Software 主张「停止 = 崩溃，启动 = 恢复」，不依赖优雅关闭钩子 [50]。→ 迁移每一步必须可在任意点崩溃后重入；不能把正确性寄托在 `finally` 或信号处理上。

### 反面

- **跨存储事务不存在，saga 也不提供原子性。** Sagas 没有自动回滚、没有隔离，补偿是语义动作 [45][47]；outbox 也没有共享事务，2PC 不是选项，relay 至少一次且开发者可能忘记发布 [46]。→ 任何「迁移失败自动全部回滚」的承诺都是假的；D2 只能承诺「可续跑 + 前向修复 + 从快照恢复」。
- **「容忍未知版本」会静默禁用迁移。** Cognee 的 `pending_migrations` 对不认识的 stored revision 返回空列表并只打 WARNING（与 Alembic 直接报错相反），而这同样可能来自迁移 slug 被改名或 revision 行损坏 [21]。→ 权威存储必须 fail-closed；只有派生存储可以 tolerate-newer 并重建。
- **把归档当备份是错的。** Temporal archival 是实验性、异步、最多 5 分钟重叠，读侧还要按 `(work_uid, run_id, revision)` 去重 [26]。→ 不能用归档代替 D4 的快照；也不能用「归档成功」证明可恢复。
- **级联删除没有上界。** DBOS 的级联删除与 Langfuse「外部字节先删、指针最后删」的顺序说明：删除顺序错了会留下不可重试的悬挂 [22][24]。→ D3 必须定义逆序 + effect log；不能「删 Work 时顺手删所有引用」。
- **「备份存在」不等于「可恢复」。** GitLab 的备份静默失败、可用快照落后约 6 小时 [40]。→ D4 的 verify 与 drill 必须独立于备份任务的成功退出码。
- **压缩/摘要不能替代原始记录。** The Complexity Trap 报告 masking 约把成本减半，但这是有损的上下文处理 [51]。→ 审计与验收记录不能依赖摘要；D5 的 tombstone 要保留 digest 与原因，而不是「摘要里提过」。
- **保留策略只按时间会丢审计。** Mastra 的 `maxAge` 直接按 anchor 删除 [25]，没有 legal hold 概念。→ D5 的双字段模型是对这类「时间到就删」的直接否定。
- **过度激进的驱逐会伤害交互。** Kubernetes 的 0s grace 适合无状态 Pod，不适合正在编辑的 Work [38]。→ D6 的 critical 拒绝写必须带解释与可操作路径，且 soft/high 先做 slowdown。
- **单副本校验和只能报告不能修复。** FAST'08 的静默损坏率说明检测重要，但没有冗余时无法恢复 [34]。→ D7 对权威数据必须配 D4 备份；不能宣称「有 checksum 就不会丢」。
- **本地文件系统没有服务端强制。** S3 Object Lock 的 compliance 模式由服务端拒绝缩短与删除 [27]，本地文件系统没有等价物。→ D5 的 legal hold 是「本模块自觉遵守 + 审计」，不是不可绕过的硬件保证；必须写进风险。
- **NIST 的 crypto-erase 有前提。** SP 800-88 §2.6.3 讨论的是密钥销毁式擦除，前提是数据在写入时已按对象加密且密钥可销毁 [48]。→ 当前 Kiana 没有对象级加密，D5 不得宣称「安全擦除」。
- **删除权有例外与副本。** GDPR Art 17 规定删除权，同时列出例外，并涉及副本/备份 [49]。→ D5 的 tombstone + 备份保留期 + legal hold 必须能解释「为什么某些副本还在」。

### 证据如何影响设计（一句话）

版本门来自 Confluent/CRD/DBOS，迁移 journal 来自 Cognee/DBOS/Langfuse，删除标记来自 S3/Kafka，根闭包来自 Nix/Git gc，备份校验来自 SQLite/restic/GitLab，水位来自 Kubernetes/RocksDB/PostgreSQL，损坏检测来自 FAST'08/ZFS/SQLite，持久性来自 Files are hard/fsyncgate；而 saga/outbox 的反面证据决定了本模块**不承诺**跨存储原子回滚。

## 设计决策（D1, D2...）

### D1 单一注册表 + 每存储版本 + `StorageEpoch` 兼容集；权威存储 fail-closed，派生存储 tolerate-newer 后重建

**决策**

1. 注册表是代码内的单一静态表：`kiana_durable::schema::registry() -> &'static SchemaRegistry`。每个 `StoreDescriptor` 至少声明：
   - `kind`（稳定字符串，如 `work-ledger`、`session-jsonl`、`evidence`）；
   - `owner_module`；
   - `class: Authoritative | Derived | Ephemeral | Config`；
   - `current_version`、`min_readable`、`min_writable`；
   - `compat: Backward | BackwardTransitive | Full | Forward | None`；
   - `upgrade_order: u32`（同一 epoch 内的迁移顺序）；
   - `downgrade: Reject | ReadOnly | Lossy { 提示 }`；
   - `version_source`（版本号在文档的哪个字段，或由 stamp 单独记录）。
2. 构建时由注册表生成 `<root>/meta/schema.lock`（规范化 JSON，走 `kiana-json`），内容是 `{format: "kiana.schema-lock.v1", stores: [...], lock_hash}`；CI 校验代码表与 lock 文件一致。lock 文件进版本库，作为「本次发布声明支持什么」的机器可读契约。
3. 兼容性不在运行时做 N×M 组合判断，而用 `StorageEpoch`：一个 epoch 是一组 `{store_kind: version}` 的有序向量，`epoch_id = sha256(canonical_json(versions))`。二进制声明 `supported_epochs: &'static [EpochId]`（通常是当前 + 上一个 + 显式迁移源），数据根在 `meta/stamps.json` 记录自己的 epoch。打开时只做三种判断：
   - 数据根 epoch ∈ supported → 按各存储 stamp 打开；
   - 数据根 epoch 更旧且存在迁移计划 → 要求先 `migrate`，普通会话拒绝写；
   - 数据根 epoch 更新或不在 supported → 权威存储 `Refuse`，派生存储 `Rebuild`，配置存储 `ReadOnly`（并在 doctor 中显示）。
4. 权威存储遇到「文档版本 > 本二进制已知版本」或「epoch 未知」时，永远不写，不允许「先读着看看」；只读诊断（doctor/verify/export）可以打开。派生存储（搜索索引、上下文投影、memory summary、telemetry buffer）可以 tolerate-newer，但必须删除并重建，**绝不反向写回权威**。
5. 降级默认 `Reject`。只有显式标记 `downgrade: Lossy` 的存储允许旧版本只读打开并提示「比此版本新的字段将被忽略/丢失」；Work 账本保持 MIGRATION-AND-COMPATIBILITY §2 已承诺的行为：旧二进制拒绝 v2 并提示回滚方式。
6. 注册表变更的批准规则（拍板，不留待定）：
   - 字段版本 bump、`min_readable` 提高、`class` 变更、`compat` 降级，必须有 ADR，并由 owner 模块的 reviewer + 本模块 reviewer 共同批准；
   - 只增加 `Derived` 存储、或降低 `current_version`（不可能）、或增加向后兼容字段且兼容模式不变，可由 owner 模块 reviewer 单独批准；
   - 任何变更必须同时提交：注册表 diff、`schema.lock` diff、迁移实现、兼容性测试；缺一即 CI 失败。
7. 多 root：每个 managed root 有独立 epoch 与 stamps；跨 root 不共享 epoch。`storage status` 汇总所有已知 root；`migrate` 默认只作用于指定 root，跨 root 迁移必须显式 `--all-roots` 且逐个 root 顺序执行。

**理由**

- 现状是「每个 crate 自己定义版本」：Work 账本 `DocDefinition` 版本 1、payload `version: 2`，两者已经不一致（[5]）；后台任务新增 `Queued`/`AllowUnverified` 枚举却没有版本 bump（[7]）；memory 有 4 个互不关联的 `FORMAT_VERSION`（[11]）。没有一个地方能回答「这个二进制能安全打开哪些已存在的数据」。
- 单独的「全局版本号」会把任一存储的改动放大成全量迁移；单独的「每存储版本、无 epoch」又会回到 N×M 组合判断。epoch 把组合收敛为发布级的少数几个声明。
- 权威 fail-closed 是 ADR-015 与 MIGRATION-AND-COMPATIBILITY 的直接要求；派生 tolerate-newer 有 DBOS/Codex 的先例（[22][23]）。

**依据**

[5][7][11][1][2][3][19][20][21][22][23]。

**反面证据与应对**

- 反面：Confluent 默认 `BACKWARD` 不传递，稀疏版本会漏测（[19]）。应对：Work 账本、session JSONL、memory 这类有多代历史的数据一律用 `BackwardTransitive` 测试全部历史版本，而不是只测上一版。
- 反面：Cognee 对未知 revision 只警告不报错，结果可能是迁移被静默禁用（[21]）。应对：权威 class 的未知版本一律 `Refuse`；错误信息带 store、期望版本、实际版本、二进制版本与「如何回滚/升级」的指引。
- 反面：epoch 本身可能退化成「手工拼版本组合」。应对：epoch 只由发布流程生成（`schema.lock` 的 hash 就是 epoch 的输入之一），不允许运维/插件手写；`storage doctor` 校验 lock 与运行时注册表 hash 一致。
- 反面：集中注册表会成为审批瓶颈。应对：字段语义与默认值仍归 owner；注册表只登记版本与兼容，常规字段新增不改注册表；只有破坏性变更才触发双 reviewer。
- 反面：单机产品没有中心 apiserver，无法像 CRD 那样做在线转换（[20]）。应对：迁移离线/写屏障执行；普通会话在 `Migrating` 状态只读；不做「在线双写所有存储」的过度设计。

**被否决的备选**

- **每个 crate 自己管版本，不要注册表**：无法回答跨存储能否一起打开；已经出现版本不一致与未版本化枚举。
- **一个全局版本号**：任一存储变更都强制全量迁移，违背 02 的独立迁移与最小爆炸半径。
- **运行时注册表（插件可注册）**：扩展不可信，安全与审计不可控；第三方扩展只能使用已登记的存储，不能新增存储 class。
- **完整 N×M 兼容矩阵**：组合数量不可维护，且大多数组合永远不会出现；epoch 只声明实际发布过的组合。
- **权威存储也 tolerate-newer**：旧写者会静默覆盖新字段；DBOS 明确只对派生存储放宽（[22]）。

### D2 迁移 = 规划/执行分离 + 持久迁移日志 + 每步幂等 + 全局写屏障；只承诺可续跑与前向修复，不承诺跨存储原子回滚

**决策**

1. **规划与执行分离。** `storage migrate --plan` 只读扫描，产出 `MigrationPlan`：`plan_id`、`from_epoch`、`to_epoch`、`steps[]`（每步 `store / from / to / strategy / backup_required / estimated_bytes / idempotency_key`）、`preconditions[]`、`estimated_total_bytes`、`compensation`。`--apply` 才写；apply 前重新校验 plan 的 hash 与当前 stamps 一致，不一致则拒绝并要求重新 plan。
2. **写屏障。** 迁移在 managed root 上获取唯一 `MetaLock`（`meta/migration.lock`，flock + `owner_epoch` fencing），然后：
   - 对所有已打开的会话存储要求「无其他进程持有 `owner.lock`」；扫描 root 下所有 `owner.lock` 并逐一尝试 flock，任一失败即拒绝迁移；
   - 在 `stamps.json` 把受影响存储置为 `Migrating`；
   - 之后所有存储打开路径看到 `Migrating` 或 epoch 不匹配，都返回 `MigrationInProgress`（只读诊断仍可用）。
3. **持久迁移日志。** 每次 apply 先写 `meta/migrations/<plan_id>.journal`（append-only），每步记录 `Started / StepDone / StepFailed / Skipped / Finished / Aborted`，含 `step_id`、前后版本、输入 hash、耗时、字节数；同时追加到 `meta/migrations.jsonl` 审计索引。日志每行 fsync；完成时 fsync 目录。
4. **每步幂等。** 每步带 `idempotency_key = sha256(plan_id || step_id || from || to || input_hash)`；`--resume` 重跑时若目标版本已达成则 `Skipped`，若输入 hash 不匹配则 `StepFailed` 并要求人工。目标存储自身的原子性由它的写原语保证：JSONL commit marker、SQLite 事务、纯文件 temp+rename+fsync（[9][35][41]）。
5. **顺序。** 同一 epoch 内按 `upgrade_order`，同 store 内按 `expand → backfill → switch → contract`：
   - expand：新增可选字段/新表，旧代码仍可读写；
   - backfill：填充新字段/新索引，幂等、可暂停；
   - switch：读路径切到新版本，旧字段仍写；
   - contract：删除旧字段/旧表，只在**下一个发布窗口**做，且要求所有 supported_epochs 都已升级。
6. **部分失败。** 任一步失败：写 `StepFailed`，把该 store 置 `Dirty`，停止后续步骤，保留已完成的步骤；`--resume` 从最后一步继续。若失败发生在跨存储引用阶段（见下），不自动回滚，继续完成剩余步骤，最后进入「迁移完成但引用有缺口」的可读状态，并禁止 GC，直到 `verify_refs` 通过或人工确认。
7. **引用快照。** 涉及跨存储引用的步骤（例如证据从内联改为独立存储、Work 记录从 `records` 镜像改为 `works` 权威）在开始时记录 `ref_snapshot_hash`（`work_uid` 集合 + `evidence_digest` 集合的规范化 hash），结束时重算并写 `RefDelta`；不一致不失败，但进入 `NeedsRepair` 并在 `storage status` 高亮。
8. **回滚。** 唯一被支持的「回滚」是：用 apply 前强制生成的 root 快照执行 D4 的 `restore`。这是显式操作，会先把当前 root 改名为 `root.quarantine-<ts>` 保留现场，不是自动。迁移本身不执行反向数据转换；`schema.lock` 里 `downgrade: Reject` 的存储不提供降级迁移。
9. **记录。** 全局 `meta/migrations.jsonl` 的每条记录包含 `binary_version`、`started_at`、`finished_at`、`plan_hash`、`backup_ref`、`journal_hash`、`operator`（本地用户名或 `local`）、`result`。迁移完成后 `storage status` 必须能显示「上次迁移做了什么、从哪个 epoch 到哪个 epoch、备份在哪」。
10. **迁移期间的禁止项：** 不运行 GC、不运行 compact、不创建新备份（除 plan 要求的 apply 前快照）、不打开新的写会话、不接受插件写；`MetaLock` 与现有 `owner.lock` 共同保证。

**理由**

- Kiana 的持久化跨越 JSONL 文档、SQLite、纯文件与 workspace 文件，没有跨存储事务；saga 也没有原子性与隔离（[45][47]）。唯一诚实的承诺是「可续跑、可诊断、可从快照恢复」。
- Cognee/DBOS/Langfuse 分别证明：单 head + stamp、锁后重读版本、状态机 + 租约，足以在没有分布式事务的情况下把迁移做成可运维流程（[21][22][24]）。
- Crash-Only 原则要求每一步都能在任意点崩溃后重入（[50]）；写屏障是防止旧代码在迁移中写入的唯一可靠办法。

**依据**

[21][22][24][45][46][47][50][1][2][5][9][35][41]。

**反面证据与应对**

- 反面：saga 的补偿可能失败，也可能覆盖用户新产生的数据（[45]）。应对：不自动补偿业务数据；回滚只能从 apply 前快照整体恢复，并把当前 root 隔离保留。
- 反面：写屏障会阻塞用户。应对：`--plan` 必须给出预计耗时与空间的区间；超过阈值（默认 30 秒或 1 GiB）要求交互确认；迁移在后台进度可见，用户可取消到「可续跑点」，取消不是回滚。
- 反面：迁移日志本身可能损坏。应对：行 hash 链 + 每行长度/CRC；读侧从尾部找最后一条可解析且 hash 匹配的记录，之后的尾部截断（与 JSONL 未确认尾部语义一致，[9]）；中间损坏则 fail-closed，要求 restore 或人工。
- 反面：写屏障依赖 flock，而网络文件系统不保证。应对：启动时检测文件系统类型；检测到 NFS/SMB 等网络 FS 时拒绝迁移，并提示把数据根放到本地盘（与 `durable_store` 的 owner 锁限制一致，[8]）。
- 反面：跨存储引用检查可能拖慢迁移。应对：先做集合 hash，不一致再做逐对象诊断；`--verify-refs=fast|full` 可选，默认 fast。
- 反面：`contract` 阶段删除旧字段后，回滚窗口关闭。应对：contract 只在下一个发布窗口执行，并在 `schema.lock` 中把 `min_readable` 提高作为显式动作；旧二进制在此之前仍可读。

**被否决的备选**

- **自动跨存储回滚**：无法保证，且会删除迁移后用户新产生的 Work；saga 的反面证据已说明。
- **把迁移元数据写进业务文档**（现状 `legacyBackup` + `migration` 对象，[5]）：随文档删除/复制，旧二进制可能当业务字段，且无法跨存储。
- **迁移与普通会话并行、只靠版本号判断**：旧代码会继续写旧 schema；必须在打开路径上有写屏障。
- **迁移期间允许 GC/compact**：会把迁移所需的旧对象回收，造成不可恢复的半迁移。
- **每次迁移都全量重建所有派生存储**：成本高且不必要；派生存储按需重建（D7），迁移只做版本转换。

### D3 引用完整性 = 命名引用 + 诊断 + 删除逆序；不用外键、不用跨存储事务

**决策**

1. **引用形式白名单。** 跨存储引用只允许：
   - `ObjectRef::Work { work_uid, revision? }`；
   - `ObjectRef::Digest { sha256, kind }`（证据、产物、导出包）；
   - `ObjectRef::Session { session_id }`（只作归属线索，不作主键）。
   禁止绝对路径、禁止 `work_id`（会话内 i64）跨会话引用、禁止行号/字节偏移作为引用、禁止把 `records` 的下标当身份。
2. **单向引用。** 引用方保存 `target + target_revision`；被引用方不维护反向索引。反向索引是派生数据，可重建；悬挂必须能直接从引用方看出来，而不是依赖索引。
3. **`verify_refs` 是诊断，不是约束。** 输出 `RefReport { dangling: Vec<RefEdge>, ambiguous, duplicate, newer_revision, checked_at }`。普通启动不因悬挂而失败（否则删一个旧会话就开不了机）；但以下路径必须运行并 fail-closed：
   - 迁移结束（D2）；
   - 备份结束（D4）；
   - 恢复结束（D4）；
   - 新写 `Accepted` 验收记录时，其 `evidence_digest` 必须存在（验收事实不可回滚，不能在悬挂上宣布完成）。
4. **删除逆序。** 删除按依赖方向逆序执行，每一步写 `DeletionRecord`：
   1. 派生数据（索引、投影、摘要、context checkpoint）；
   2. 外部副作用（已发出的 HTTP/Git push/外部文件）—— 由 effect log/outbox 标记，不物理回滚；
   3. 引用方记录（session 中的 focus/scope、Work 的引用边）；
   4. 被引用对象（证据 blob、Work header、session 文件）；
   5. 最后写 tombstone（见 D5）。
   删除在某对象的 owner 写租约或 `MetaLock` 下执行；不允许「边跑边删」。
5. **悬挂处理。** 悬挂引用不自动修复、不自动删除；保留 tombstone（`target_id`、`kind`、`deleted_at`、`reason_code`、`deleted_by_request`），读侧显示 `Missing { since }`。只有 owner 模块可以宣布「业务上可清理」，本模块执行清理并记录。
6. **新写入。** 普通引用在写入时不跨存储校验存在性（避免读放大与锁顺序问题），由后台 `verify_refs` 收敛；但 `Accepted` 验收记录例外，必须在同一操作内校验 `evidence_digest` 存在且可读，否则拒绝验收。
7. **重复与歧义。** 同一 `work_uid` 在多处出现且 revision 冲突 → `ambiguous`；同一 digest 指向不同大小/类型 → `duplicate`（通常是损坏或算法 bug），两者都报告，不自动选一个。

**理由**

- 本地多存储没有共享事务，外键与 2PC 都不可用；outbox/saga 的经验是「本地事务 + 幂等 + 对账」（[46][47]）。
- S3 的 delete marker 与 Kafka 的 tombstone 说明「删除」必须是显式记录，而不是静默消失（[27][28]）。
- 15 的证据存储按内容寻址、永久 tombstone 设计（[17]），本模块必须与它对齐，而不是另造一套引用语义。

**依据**

[17][27][28][45][46][47][2][5]。

**反面证据与应对**

- 反面：写入时不校验存在性，会让悬挂只在迁移/备份后才暴露。应对：验收路径 fail-closed；迁移/备份/恢复后强制 verify；`storage status` 常驻显示最近一次 verify 的悬挂数。
- 反面：反向索引重建有 bug 会掩盖悬挂。应对：`verify_refs` 直接扫描引用方，不依赖反向索引；索引只用于性能。
- 反面：删除顺序仍可能被并发写打断。应对：删除在 `MetaLock` 或目标 Work 的写租约下进行；删除期间该 Work 进入 `Deleting`，拒绝新写入。
- 反面：tombstone 永久保留会无限增长。应对：tombstone 只存 id + kind + digest + 时间 + reason code + 请求 id，单条约 200 字节；默认保留 10 年，`purge-tombstones` 需审计并明确告知会失去解释能力；配额中预留 tombstone 空间。
- 反面：`work_id` 在现有代码里被当作便捷键（[5]），完全禁止会增加改动量。应对：允许在**同一会话**内用 `work_id` 作为显示别名，但持久化引用、备份 manifest、跨会话导入一律用 `work_uid`；在 schema 层用新类型 `WorkRef` 强制。

**被否决的备选**

- **SQLite 外键/触发器跨存储**：跨文件无法生效，且会引入第二个写权威。
- **两阶段提交**：本地没有事务协调器，恢复复杂，收益不成比例；saga 已说明没有隔离。
- **自动级联删除**：15 已把 DBOS 的级联删除当反例（[17][22]）；会留下不可重试的外部副作用。
- **只用路径引用**：重命名、迁移、备份恢复后立即失效，且不可校验。
- **在写入路径上强校验所有引用**：读放大、锁顺序复杂，且旧数据会大量误报；改为异步收敛 + 验收例外。

### D4 备份 = 自描述、逐对象校验的快照集；恢复 = 全量替换 + 验证 + 演练；身份保持，外部副作用对账

**决策**

1. **粒度三档。** `session`（单会话：session JSONL + 该会话 Work 文档 span + 证据引用清单）、`work`（单 Work：ledger span + 证据 + 产物指针）、`root`（整个 managed root）。默认自动备份：迁移前必做 `root` 快照；常规每日一次 `root` 增量集合；用户可显式任选。
2. **一致性。** 备份在 `MetaLock` 下取 `SnapshotCtx { epoch, deadline, cancel }`：
   - 先 `quiesce`：停止接受新写入，等待在途 commit 完成（每个存储提供 `quiesce`，超时则备份失败，不静默降级）；
   - JSONL：因写入已停止且 commit marker 已 fsync，可直接复制 main + sidecar；或走 `export` 生成规范 JSONL；二者取其一，v1 选复制 + 校验；
   - SQLite：用 backup API / `VACUUM INTO` / `sqlite3_rsync`，禁止 `cp` 活跃库（[35]）；
   - 纯文件：读文件 + 校验，temp+rename 语义下不读半文件。
3. **自描述 manifest。** 备份是一个目录：`backup-<epoch>-<ts>/manifest.json` + `objects/`（按 sha256 命名，可选硬链接去重）+ `journal.jsonl`。`manifest.json` 走 `kiana-json` 稳定序列化，包含：
   - `format: "kiana.backup.v1"`、`epoch_id`、`created_at`、`binary_version`、`root_id`；
   - `objects[]: { path, store, kind, size, sha256, store_version }`；
   - `excluded[]: { path, reason: "credential" | "lock" | "ephemeral" }`；
   - `chain_prev`（上一个备份 manifest 的 hash）、`total_hash`。
   每个对象单独 sha256；manifest 自身 hash 追加到 `meta/backups.jsonl`。备份目录权限 0700，文件 0600，继承 umask 但不得放宽。
4. **恢复。** `storage restore --backup <dir> --verify-only` 先做：所有对象 sha256、manifest `total_hash`、`epoch_id` 是否在 supported_epochs、目标 store 版本是否可读。`--apply` 步骤：
   1. 再次确认无写者（`MetaLock` + owner.lock 扫描）；
   2. 当前 root 整体改名为 `root.quarantine-<ts>`（**不删除**）；
   3. 从备份展开到新 root；
   4. 逐对象校验，失败则删除新 root 并把 quarantine 改回原名；
   5. 写 `RestoreRecord` 到 `meta/migrations.jsonl`（含 backup_ref、恢复前后 epoch、quarantine 路径）；
   6. 启动 `storage doctor --all` + `verify_refs`。
   恢复是离线操作，不自动执行。
5. **身份保持。** `work_uid`、`session_id`、`evidence_digest` 原样保留；恢复后不重新分配 ID，不重写时间戳，不重新计算验收结论。恢复单个 Work 到已有 root 属于 02 的 `import`，不是本模块的 `restore`；本模块只做整 root 替换。
6. **外部副作用对账。** 恢复后运行 `reconcile_external`：读取 effect log/outbox（20 的 dispatch/result 记录），与外部可观察状态（Git 远端、已写文件、已发请求的幂等键）对比，产出 `ExternalDiverged[]`。不自动重放、不自动补偿；交给 Work owner 决定补记账或重试。恢复不宣称「外部世界回滚」。
7. **备份验证与演练。** 每个备份创建后：
   - 自动 `verify`（重读全部对象 + hash + manifest 结构）；
   - 每 7 天对最近 7 个备份做一次 restore drill：恢复到临时目录，只读打开、`doctor --all`、`verify_refs`、与源 manifest 对比对象清单；
   - drill 结果写入 `meta/backups.jsonl`（`verified_at`、`drill_result`、`objects_checked`）；
   - 未通过 drill 的备份标 `unverified`，`restore` 默认拒绝，需 `--force-unverified` 并显示风险。
8. **保留。** 默认保留最近 7 个日备份 + 4 个周备份 + 最近一次成功迁移的前后快照（迁移前快照在下次成功迁移后 30 天删除）。备份删除走 D5 的 GC，不绕过 legal hold；`root` 快照本身若被 hold 引用则不可回收。
9. **空间检查。** 备份目标（可能是另一块盘）必须单独检查水位与剩余空间；估计 `所需 ≈ 源 root 大小 × 1.1`（JSONL 压缩前），不足则拒绝并提示。备份到外部路径时，manifest 记录 `root_id` 与源绝对路径，但恢复时不依赖原路径。

**理由**

- SQLite 官方明确活跃库不能直接复制（[35]）；GitLab 事故证明「备份任务成功」不等于「可恢复」（[40]）；Files are hard 说明未 fsync 的文件不能当作持久（[41]）。因此备份必须是「快照 + 逐个对象校验 + 演练」。
- Work 身份是产品承诺（[1][2][3]），恢复重编号会破坏外部引用与用户认知；身份保持是硬要求。
- 外部副作用无法回滚（[45][46]），必须显式对账而不是假装原子。

**依据**

[1][2][3][16][17][27][31][35][40][41][45][46][26]。

**反面证据与应对**

- 反面：quiesce 会短暂阻塞用户。应对：UI 显示「备份中」；单次 quiesce 上限（默认 2 秒，可配置），超时则备份失败并提示「稍后重试」，不静默跳过对象；会话级备份可在 turn 边界做，root 级备份默认在空闲时。
- 反面：内容寻址去重增加复杂度。应对：v1 不去重，`objects/` 允许重复，manifest 只记录 sha256；同文件系统可用硬链接作为优化，失败退化为复制。
- 反面：整 root 恢复会丢掉备份后新产生的数据。应对：恢复前把当前 root 改名为 quarantine 保留；`restore --diff` 输出备份与当前的对象/Work 差异；用户可把新 Work 导出后按 02 的 import 导回。绝不静默覆盖。
- 反面：restore drill 成本高（时间/磁盘）。应对：默认每周 + 迁移前；drill 在临时目录只读执行，结束后删除；磁盘不足时至少做 manifest 校验 + 1% 对象抽样，并标记 `partial-drill`，同时把该备份标为 `unverified`。
- 反面：manifest 的 hash 链只防误改，不防恶意重写。应对：不宣称防篡改；需要强保证时导出到外部存储并由 audit-trace 锚定（规划中）。
- 反面：备份包含凭据会泄露。应对：D10 默认排除 `auth.json`、`mcp-auth.json`、`*.lock`、socket/临时文件；manifest 记录 `excluded`。

**被否决的备选**

- **`cp -r` 数据根**：活跃 JSONL/SQLite 不一致，会在恢复时二次损坏。
- **只备份 Work 账本文档**：证据与 session 丢失，Work 无法解释（02 边界 1 已声明账本不存证据原文）。
- **恢复时重新分配 ID**：破坏外部引用与身份连续性。
- **自动恢复（启动发现损坏就恢复）**：会掩盖根因并覆盖可诊断现场；恢复必须显式。
- **把 Temporal archival 当备份**：实验性、异步、有重叠窗口（[26]）。
- **备份时在线复制活跃 SQLite**：SQLite 文档明确禁止（[35]）。

### D5 保留 = `retain_until` + `legal_hold` 双字段 + pin 根闭包；删除 = 标记 + tombstone，不物理擦除

**决策**

1. **中央保留登记簿。** 每个 managed root 有 `meta/retention.jsonl`（append-only，可 compact）：每条 `RetentionEvent { seq, target: ObjectRef, kind: SetRetainUntil | ExtendRetainUntil | SetHold | ReleaseHold | RequestDelete | Marked | Collected | Tombstoned, value, actor, reason, at }`。对象的有效状态 = 按序应用所有事件后的结果。登记簿是保留与 hold 的唯一权威；业务文档不内嵌保留字段（避免随文档删除而丢失）。
2. **双字段语义。**
   - `retain_until: Option<Timestamp>`：到期后对象**可以**进入回收候选，但不是自动删除；只允许延长（`ExtendRetainUntil`），缩短必须走 `RequestDelete` 并记录。
   - `legal_hold: Option<LegalHold { authority, reason, scope, created_at, review_at }>`：独立于 `retain_until`；有 hold 的对象任何 GC（包括用户删除请求）都不得回收。解除 hold 必须写 `ReleaseHold`（authority + reason + release_at）。
   这直接采用 S3 Object Lock 的双字段模型（[27]）。
3. **GC 是根闭包。** 根由各 owner 通过 `PinRoot` trait 注册：
   - 02：所有未归档、未删除的 Work header + `Accepted` 验收记录；
   - 15：所有 `PINNED`/`RETIRING` 证据与永久 tombstone；
   - 16：验收记录引用的 criteria hash 与结果；
   - 本模块：未完成的迁移快照、备份 manifest 链、retention 登记簿自身；
   - 03/12：活跃会话的 focus/scope 与未关闭 checkpoint。
   从根出发沿引用图求可达闭包；不可达对象才进入候选。**hash 字符串本身不是根**（Git gc 的反面教训，[29]）。
4. **回收三阶段。** `mark`（写 `Marked`，进入 `RETIRING`）→ 宽限期（默认 24 小时；磁盘 critical 时可缩到 10 分钟并记录原因）→ `collect`（物理删除并写 `Collected` + `Tombstoned`）。`mark` 与 `collect` 分离，类似 restic 的 forget/prune（[31]）；`collect` 后必须能通过 `verify_refs` 说明哪些引用现在是悬挂。
5. **用户删除请求。** `RequestDelete { target, reason, actor }`：
   - 若存在 `legal_hold` → 拒绝，返回 hold 的 authority/reason/review_at，并说明解除路径；
   - 否则写 tombstone（`target`、`kind`、`digest`、`deleted_at`、`reason_code`、`request_id`），把对象置 `RETIRING`，进入宽限期；
   - 宽限期后 `collect`。若对象被其他根引用（例如证据被另一个 Work pin），只减少该引用，不删除字节；由 pin 闭包决定最终是否回收。
6. **删除后的可解释性。** 验收记录保存 `evidence_digest + criteria_hash + result + decided_at`；证据被删后，`explain_acceptance(work_uid)` 仍返回：
   - 依据的 digest、被删除的时间、删除请求 id 与 reason code；
   - 若 legal hold 存在则返回「内容仍保留」；
   - 若备份中仍有该对象，返回备份引用（但不自动恢复）。
   不返回已删除内容。
7. **保留默认值（策略，可配置，不是语义）。** 本模块不自创业务保留期，只给默认值并允许 owner 覆盖：
   - 验收/审计事件：默认 10 年或永久（audit-trace 决定）；
   - Accepted 证据：365 天（15 D9）；
   - 未采用/失败证据：30 天；
   - session JSONL：90 天（可配置，用户可 pin）；
   - memory：无期限（用户可删）；
   - 备份：7 日 + 4 周 + 迁移前 30 天；
   - telemetry/派生事件：30 天；
   - tombstone：10 年。
8. **物理擦除。** 本模块只做 unlink + tombstone，不宣称「安全擦除」。当前 Kiana 没有对象级加密；NIST SP 800-88 §2.6.3 的 crypto-erase 前提不成立（[48]）。若未来引入对象级加密，必须单独设计密钥销毁流程，不能把「删文件」当「销毁密钥」。
9. **hold 治理。** `LegalHold` 必须有 authority 与 `review_at`（默认 1 年）；`storage status` 显示 hold 总数、最老 hold、即将到期 review；不允许匿名 hold。hold 的合法性由用户/组织判断，本模块只记录 scope，不自行裁决。
10. **删除权与副本。** `RequestDelete` 覆盖当前 root 与所有受管备份索引；备份中的物理删除按备份保留期自然过期，或在下次备份轮换时不再复制该对象。`explain_acceptance` 必须能说明「哪些副本仍在、为什么」（对应 GDPR Art 17 的例外与副本问题，[49]）。

**理由**

- S3 Object Lock 是成熟的两字段模型（[27]）；Kafka tombstone 说明删除标记要比数据多活（[28]）；Nix/Git gc 说明根闭包是正确性前提（[29][30]）；restic 说明标记与回收分离（[31]）；Mastra 说明「未设置 = 永久」是安全默认（[25]）。
- 验收的可解释性是产品要求（用户「提交 ≠ 验收」与「旧 Run 晚到作为历史保存」，[4]）；删除后仍能回答「当时凭什么接受」是审计的最低要求。
- GDPR Art 17 的删除权有例外与副本，不能简单承诺「删了就全没了」（[49]）。

**依据**

[4][16][17][25][27][28][29][30][31][34][48][49]。

**反面证据与应对**

- 反面：永久 tombstone 本身可能构成个人信息。应对：tombstone 只存不透明 id + digest + 时间 + reason code，不含内容；提供 `purge-tombstones` 但需审计并明确告知会失去解释能力；默认 10 年后可清。
- 反面：hold 可能被滥用为永不删除。应对：hold 必须有 authority + `review_at`；`storage status` 暴露最老 hold；到期未复核的 hold 仍生效，但产生 `HoldReviewOverdue` 事件，供审计。
- 反面：根闭包漏根会导致误删。应对：启动自检「每个 class 至少有一个 PinRoot 提供者」；`storage gc --dry-run` 打印每个候选的可达性解释；首版先在 `dry-run` 模式运行一个发布周期再允许 `--apply`。
- 反面：24 小时宽限期对磁盘紧急不够。应对：critical 水位可缩短到 10 分钟，但必须保留 tombstone 与事件；且 critical 下优先牺牲派生数据，不先动有 pin 的对象。
- 反面：中央 retention 登记簿成为第二状态权威。应对：它只登记「保留/hold/删除请求」，不登记业务状态；业务状态仍归 owner。登记簿损坏时可从备份恢复；若不可恢复，默认按「未设置 = 永久」保守处理，并报告。
- 反面：用户删除请求与备份副本冲突。应对：`RequestDelete` 记录在 backup manifest 的 `excluded`/`tombstoned` 索引中；下次备份不再复制该对象；旧备份按保留期过期；`explain_acceptance` 说明副本位置与过期时间。

**被否决的备选**

- **单一 `expires_at`**：无法表达 legal hold，也无法表达「只能延长」。
- **时间到就删（Mastra 式）**：无法解释、无法处理 hold、审计不可用（[25]）。
- **硬删除且不留 tombstone**：无法回答「历史验收依据是什么」。
- **把保留字段写进每个业务文档**：格式侵入、迁移成本高、且文档删除时保留信息一起丢失。
- **依赖文件系统快照/对象存储版本作为唯一保留手段**：本地产品不一定有，且不解决解释问题。
- **安全擦除承诺**：没有对象级加密，crypto-erase 前提不成立（[48]）。

### D6 磁盘配额 = 分级水位 + 每存储预算 + 迁移/备份预留；关键存储 fail-closed，派生先牺牲

**决策**

1. **水位。** 对每个 managed root 所在文件系统计算可用字节与可用 inode：`Normal < soft(85%) < high(92%) < critical(97%)`，inode 同阈值；另设绝对下限 `min_free = max(2 GiB, 5% of root)`（可配置）。有效水位取「百分比」与「绝对下限」中更严格者。阈值针对 root 所在文件系统，不是整块物理盘。
2. **每存储预算。** `meta/quota.json`（由 kiana-config 的 `storage` 设置生成，schema 归本模块）定义每 store 的 `soft_bytes` / `hard_bytes`；默认按近 30 天观测用量分配，未观测到的 store 使用 class 默认值。`storage status` 显示 usage / budget / watermark / 增长速率 / 预计耗尽天数。
3. **预留。** `reserve = max(512 MiB, 5% of used)`，且迁移与备份各自需要额外预留：
   - 迁移 `--plan` 必须估算 `estimated_total_bytes`，按 1.2 倍安全系数；若 `available - estimated < reserve`，拒绝 apply，并给出「先 GC / 先备份到外部 / 减小迁移范围」的选项；
   - 备份目标单独检查；不足则拒绝，不生成半备份。
4. **降级顺序（先牺牲 → 后牺牲）：**
   1. 派生/可重建：tool 输出缓存、搜索索引、上下文投影、context checkpoint、telemetry buffer；
   2. 可再生：已关闭且无 pin 的旧 session、旧备份（非迁移前）；
   3. 用户可选：旧 session、旧 memory（必须提示并记录）；
   4. 关键：Work 写入、验收、证据 pin、迁移 journal、`meta/`、config、owner/lock —— **拒绝写，不丢弃**。
   关键存储在 `critical` 水位下返回 `QuotaExceeded { store, watermark, available, policy }`，而不是删除旧数据；这与 PostgreSQL「数据盘满报错、WAL 盘满可能 PANIC」的不对称一致（[37]），也符合 KIP-112 的教训：不能为了继续写业务数据而牺牲 journal（[28]）。
5. **写前准入。** 每次 commit 前在存储锁内估算本次写入字节数并检查：`usage + write > hard_bytes` 或水位 `critical` → 返回 typed `QuotaExceeded`；高水位时对非关键写做 slowdown（批合并、延迟 flush），但不无限阻塞用户。RocksDB 的 `no_slowdown → Status::Incomplete` 是先例（[39]）；Kiana 用显式错误码，不用挂起。
6. **回收/压缩。** `compact` 与 `gc` 是后台任务，按批执行（参考 Codex 的写时裁剪与分批回收，以及 Kubernetes 的多阈值驱逐，[23][38]）：每批后重新读水位；`compact` 与 `gc` 共享 `MetaLock`，迁移/备份期间禁止。`compact` 负责 SQLite `VACUUM`、JSONL `.reclaim` 清理、sidecar 重写；`gc` 负责 D5 的对象回收。二者都不得绕过 pin 与 hold。
7. **可诊断性。** 始终为 journal + doctor 输出保留 `reserve`；doctor 可写 stdout/外部文件。`QuotaWatermark { level, store, available, inodes }`、`WriteRefused`、`GcCollected { bytes, objects }`、`ReserveBreached` 写入审计事件，供 22 的评测与用户解释。
8. **配额不是 token 预算。** 与 11 的 `budget-governor` 明确分开：token/费用预算管模型调用，存储配额管磁盘；两者只在 UI 汇总，不共享账本。

**理由**

- Kubernetes 用 nodefs/imagefs/inode 多阈值驱逐（[38]），RocksDB 用 slowdown/stop 分级（[39]），PostgreSQL 用数据盘/WAL 盘不对称行为（[37]），Codex 用每分区配额 + 写时裁剪（[23]）。这些共同说明：分级水位 + 写前检查 + 关键路径预留是必要的。
- 当前 Kiana 只有 memory 的 `max_total_bytes = 2,000,000`（[11]），其他存储没有任何配额；一次失控的日志或证据写入就能占满 `~/.kiana` 或 workspace 盘。
- 「先牺牲派生」符合可重建原则（D7），也避免「为了继续跑而删审计」这种不可接受的行为。

**依据**

[11][23][28][37][38][39][7][9]。

**反面证据与应对**

- 反面：阈值是启发式，会误报/漏报。应对：可配置 + 自适应（近 30 天增长速率、剩余天数 < 7 天也触发 soft）；`storage status --explain` 给出触发原因。
- 反面：拒绝写会让用户丢当前操作。应对：拒绝前先尝试降级（compact 派生、提示删除旧数据、导出到外部）；错误信息包含「释放 X MiB 可继续」的估计；不静默拒绝。
- 反面：inode 可能先于字节耗尽。应对：同时监控 inode；证据/JSONL 这类小文件多的存储单独设 inode 预算与文件数上限。
- 反面：配额检查有 TOCTOU。应对：commit 时在存储锁内二次检查；宁可多拒一次，不写爆；对迁移/备份用预留而非事后检查。
- 反面：迁移估算可能低估。应对：1.2 倍安全系数；apply 中每批检查，不足则暂停并保留 journal（可续跑），不进入 Dirty 以外的破坏性动作。
- 反面：critical 下缩短 GC 宽限可能误删。应对：只对「已 mark 且无 pin/hold」的对象缩短；先牺牲派生；所有缩短都记录原因与操作者。

**被否决的备选**

- **无配额，靠用户清理**：KIP-112 与 Postgres 的反面例子说明单盘写满会拖倒整个系统（[28][37]）。
- **只按字节、不看 inode**：小文件存储会先撞 inode。
- **critical 时丢弃最旧数据**：会删审计/验收，不可接受且无法解释。
- **全局 FIFO 淘汰**：无法区分权威与派生，会误删 Work。
- **迁移与普通写共享预算且无预留**：迁移中途 ENOSPC 会留下半迁移状态。
- **把所有存储放在同一水位策略**：config/journal 与 cache 的牺牲优先级必须不同。

### D7 损坏 = 检测 → 隔离 → 重建/人工；永不「损坏当空」

**决策**

1. **检测分层：**
   - 打开时：结构性检查（JSONL seq 严格递增、commit marker 完整、文档可解析、SQLite 可打开）+ 版本检查（D1）+ 必要字段检查；
   - 后台：每周 `storage verify --deep` 做校验和扫描与 SQLite `PRAGMA integrity_check`；
   - 按需：`storage verify --all` 全量。
   校验和策略：证据/备份对象 = sha256；`meta/` 行 = 行 hash 链 + CRC；JSONL 文档 = 每文档快照 hash（先做每 N 次提交或每文档，可配置）；SQLite = 页级校验由 SQLite 自身负责。
2. **隔离。** 损坏的文件/库整体移入 `<root>/meta/quarantine/<store>/<timestamp>/`，保留原路径清单与原因；不覆盖、不截断原文件。Codex 的单库隔离 + 重建是直接先例（[23]）。JSONL 的「截断未确认尾部」是正常恢复，不算损坏；只有已提交区域不一致/解析失败才算损坏（[9]）。
3. **按 class 修复：**
   - `Derived`：删除并从权威重建（索引、投影、summary）；
   - `Authoritative` 且有备份/冗余：从最近可验证备份恢复（D4）或从迁移 journal 重放到最后一致点；
   - `Authoritative` 且无备份：进入 `ReadOnlyDegraded`，不自动重建空存储；doctor 给出可导出/可人工修复的路径；
   - `Evidence`：内容寻址，从其他副本/备份恢复；缺失则 tombstone `Missing`，验收记录保留 digest；
   - `Config`：损坏时拒绝覆盖 + 复制 `.bak`（memory 已有此模式，[11]），经用户确认后才重置；
   - `Ephemeral`：删除重建。
4. **禁止「损坏 → 当空」。** 所有 `load`/`open` 必须区分 `NotFound`（合法空）与 `Corrupt`（typed error）。`AgentWriteLedger::load` 目前对解析失败、IO 错误、workdir 不匹配都返回空账本（[6]），这是 P0 级静默失忆，必须改为 `Corrupt`/`WorkdirMismatch` 并进入 D7 流程。
5. **修复记录。** `RepairRecord { id, store, action: Rebuild | Restore | Quarantine | Manual, detected_at, repaired_at, backup_ref?, loss: Option<LossEstimate> }`；`storage status` 与 doctor 必须显示「丢了什么、从哪恢复、不可恢复的是什么」。
6. **统一 doctor。** 现有 `sessions doctor` 扩展为 `storage doctor --all`，覆盖所有 class；输出稳定 JSON（`kiana-json`）供测试与 UI；`doctor` 只读，`--repair` 才修，且每类修复动作都要显式确认或 `--yes`。
7. **校验和不能替代冗余。** 单副本的 checksum 只能报告损坏，不能修复；权威数据必须有 D4 备份。ZFS 的 3 份元数据 / 1 份数据与 FAST'08 的静默损坏率说明「检测 + 冗余」必须成对（[34][36]）。
8. **读路径不自动修。** 修复只发生在 `--repair` 或显式恢复；读路径可以「降级读出可用部分」并标记，但不写回。Codex 的读时修复只用于派生索引（[23]），不适用于权威数据。

**理由**

- FAST'08 的 40 万+ 校验和不匹配与 8%（RAID 重建期间）说明静默损坏是现实概率事件（[34]）；SQLite howtocorrupt 与 fsync 失败说明「以为写成功」是常见来源（[35][41][42]）。
- 现有代码里已有正反两类例子：memory 损坏时 `.bak` + 拒绝覆盖（[11]）、JSONL poison（[9]）是正确方向；AgentWriteLedger 的「损坏当空」（[6]）是反面教材。
- 「派生重建、权威恢复」与 Skyframe 的「失效反向传递、可重建」思想一致（[52]）：能重算的不要备份，不能重算的必须有备份。

**依据**

[6][9][11][23][34][35][36][41][42][52]。

**反面证据与应对**

- 反面：全量校验成本高。应对：分层（打开时快速、每周 deep、按需 all）；大证据库按对象抽样 + 全量 manifest hash。
- 反面：自动从备份恢复可能覆盖比备份更新的数据。应对：只在用户确认或存储不可读且无其他恢复路径时执行；恢复前 quarantine 当前 root（D4）。
- 反面：校验和存在 meta 或对象头，旧写者可能覆盖。应对：权威存储 fail-closed（D1）；校验和与对象一起写，写入顺序由存储的 commit 语义保证。
- 反面：过度隔离让用户以为数据没了。应对：隔离目录保留并在 doctor 中显示路径、大小、原因；提供 `storage quarantine list|export`。
- 反面：`storage doctor --repair` 可能被误用。应对：默认 dry-run；`--repair` 需要逐项确认或 `--yes`；所有修复写 `RepairRecord` 与审计事件。

**被否决的备选**

- **损坏即删/即重建**：静默丢数据，违反审计与解释要求。
- **只依赖文件系统 checksum**：不覆盖应用层逻辑损坏，多数本地 FS 也没有。
- **读路径自动修复**：读放大、并发复杂、会掩盖 bug。
- **单一修复策略**：不同 class 的恢复源不同，必须分类。
- **把 quarantine 放在 root 之外**：恢复/清理时容易丢失现场；必须同 root 且纳入备份排除清单。

### D8 迁移日志与版本戳落在 `meta/`，fsync 文件与父目录；`Dirty` 是显式状态

**决策**

1. **目录布局（每个 managed root）：**
   ```
   <root>/meta/
     schema.lock            # 发布契约（只读）
     stamps.json            # 当前 epoch 与每 store 状态（唯一权威）
     migrations.jsonl       # 追加审计索引（hash 链）
     backups.jsonl          # 备份与 drill 记录（hash 链）
     migration.lock         # flock + owner_epoch
     migrations/<plan>.journal
     retention.jsonl        # 保留/hold/删除事件
     quarantine/<store>/<ts>/
     quota.json             # 生效的配额策略快照（运行时生成）
   ```
2. **`stamps.json` 格式：** `{ format: "kiana.stamps.v1", epoch_id, previous_epoch, stores: { kind: { version, state, updated_at } }, last_plan, hash }`。`state ∈ Active | Migrating | Dirty`。更新顺序：写同目录临时文件 → `fsync(file)` → `rename` → `fsync(parent dir)`；任一 fsync 失败返回 `DurabilityFailure` 并拒绝继续（不把「写完了但没落盘」当成功）。
3. **`migrations.jsonl` 行格式：** `{ seq, plan_id, step_id, event, at, details, prev_hash, hash }`；`hash = sha256(canonical_json_without_hash || prev_hash)`。写入后 `fsync(file)`；每 N 行或迁移结束 `fsync(dir)`。读侧从尾部向前找第一条可解析且 hash 匹配的记录，之后的尾部截断（与 JSONL 未确认尾部语义一致，[9]）；中间记录损坏则 fail-closed。
4. **锁。** `migration.lock` 用 flock（与 `durable_store` 的 `owner.lock` 相同的 unix 机制，[8]）；持锁者写 `{ pid, started_at, plan_id, epoch }` 并 `fsync`；进程崩溃后 flock 自动释放，`--resume` 依据 journal 与 stamps 决定继续/中止。`MetaLock` 的 `owner_epoch` 单调递增，旧持锁者写入的 stamps 被拒绝（fencing）。
5. **状态机：** `Active → Migrating → Active`（成功）/ `Migrating → Dirty`（部分失败，可读禁写）/ `Dirty → Migrating`（resume）/ `Dirty → Active`（人工修复后显式放行）。`Dirty` 是显式状态，不再用「版本号不匹配」隐式表达。
6. **原子性来源。** 不发明新的写原语：JSONL 用 commit marker + fsync（[9]）；SQLite 用事务 + 合适的 `synchronous`（[35]）；纯文件用 temp+rename+fsync（memory 已有正确模式，[11]）。本模块只负责「什么时候写、写什么元数据」。
7. **双写与漂移。** 业务文档里的版本字段只做自检；stamps 是权威。两者不一致 → `VersionDrift` 事件，store 进入 `Dirty`，不自动改业务文档。
8. **`meta/` 的备份。** D4 的 root 快照必须包含 `meta/`；但 `migration.lock` 与临时文件排除。`meta/` 损坏且无备份 → 只能 quarantine + 人工重建；这是明确写进风险的限制。

**理由**

- Files are hard 与 fsyncgate 明确要求 fsync 文件与父目录（[41][42]）；ext4 delayed allocation 在崩溃后可能留下 0 字节文件（[43]）。
- memory 的 temp+fsync+rename 与「索引最后写」是本地已有正确模式（[11]）；JSONL 的 commit marker/poison 也是（[9]）；把这些统一到 `meta/`，避免每个存储各写一套（现状 ledger 的 `save` 没有 fsync，[6]）。
- DBOS 的「持锁后重读版本」防 TOCTOU（[22]）；本模块用 stamps + plan hash 复核实现同样效果。
- `Dirty` 显式化是对「部分失败」的诚实表达；隐式版本不匹配会让用户无法区分「旧数据」与「坏数据」。

**依据**

[6][8][9][11][22][35][41][42][43]。

**反面证据与应对**

- 反面：双写 stamps 与业务 version 可能不一致。应对：stamps 权威；不一致进 `Dirty` 并报告；迁移完成后可重新生成业务 version 作为自检。
- 反面：`meta/` 自身损坏会导致整个 root 不可判定。应对：备份包含 `meta/`；`meta/` 有 hash 链与副本（root 快照）；损坏时 doctor 先隔离再要求 restore。
- 反面：行 hash 链不防尾部截断。应对：这是有意设计（崩溃尾部）；用 `seq` 与最后一条 `Finished` 判断；若最后一条是 `StepDone` 但无 `Finished`，视为未完成，可 resume。
- 反面：每步 fsync 慢。应对：迁移是低频操作，正确性优先；正常写入路径只在 stamps 变更时 fsync，不对每次业务写 fsync `meta/`。
- 反面：flock 在 NFS/SMB 不可靠。应对：检测到网络 FS 拒绝迁移（与 [8] 的限制一致）；提示使用本地盘。

**被否决的备选**

- **把迁移元数据写进 Work 文档**（现状 `legacyBackup` + `migration`，[5]）：随文档删除/fork 复制，旧二进制可见，无法跨存储。
- **一个 `version.txt`**：无法表达 per-store 状态与部分失败。
- **只在内存跟踪迁移状态**：崩溃后无法 resume。
- **无 fsync 的 rename**：崩溃后可能 0 字节（[41][43]）。
- **用业务文档的 version 作为唯一权威**：无法表达 `Dirty`/`Migrating`，且与存储引擎的 record version 混淆（现状 [5][13]）。

### D9 落地：增强 `kiana-durable`（registry/journal/lifecycle 原语），编排放 `kiana-coding-agent` 与 `kiana-session`，CLI 为 `kiana storage`；不新建 crate

**决策**

1. **`kiana-durable::schema`（新模块）：** `StoreKind`、`StoreClass`、`CompatMode`、`StoreDescriptor`、`EpochId`、`Epoch`、`SchemaRegistry`、`OpenMode`。纯类型 + 静态表 + 只读校验，不依赖 `kiana-session`/`kiana-config`，避免环。
2. **`kiana-durable::lifecycle`（新模块）：** `RetentionStamp`、`LegalHold`、`RetentionEvent`、`PinRoot` trait、`PinEdge`、`GcPlan`、`GcCandidate`、`DeletionRecord`、`Tombstone`、`QuotaPolicy`、`Watermark`、`QuotaDecision`。策略计算纯函数；执行由各存储 trait 实现。
3. **`kiana-durable::backup`（新模块）：** `BackupManifest`、`BackupObject`、`VerifyReport`、`RestorePlan`、`RestoreRecord`；sha256 与 `kiana-json` 稳定序列化。具体 `SnapshotSource` 由各存储 crate 实现。
4. **编排层：** `kiana-coding-agent/src/storage/`（新目录）实现 `storage status|doctor|verify|backup|restore|gc|compact|migrate|retention` 子命令；持有 `MetaLock`；遍历 managed roots；调用各存储的 `SnapshotSource` / `LifecycleStore`。`kiana-session` 提供 work/session/background 的实现与 `PinRoot`；`kiana-memory`、`kiana-config`、`kiana-session-core` 各自实现自己的部分。
5. **必须改的现状点（按严重度）：**
   - `checkpoint/ledger.rs`：`save` 加 fsync（temp + parent dir）；`load` 区分 `NotFound` 与 `Corrupt`，禁止「损坏当空」（[6]）。
   - `background/journal.rs`：持久化枚举（`Queued`、`AllowUnverified`）加 `#[serde(other)]` 或版本门；`BackgroundTaskRecord.version` 读侧校验（[7]）。
   - `work_store.rs`：`WORK_DOC` 的 `DocDefinition` 版本与 payload `version: 2` 对齐；把 `legacyBackup` 迁到 D2/D4 的外部迁移快照；读侧校验 body version（[5][13]）。
   - `durable_store.rs`：`owner.json` 增加 `schema_epoch`；打开时用 registry 校验（[8]）。
   - `session_manager.rs`：保留 `CURRENT_SESSION_VERSION: f64` 的 JS 兼容语义，但新增整数 `schema_version` 并纳入 registry；`sessions doctor` 委托 `storage doctor`（[10]）。
   - `kiana-memory`：把 4 个 `FORMAT_VERSION` 登记进 registry；索引/摘要作为 `Derived` 可重建，memory 正文作为权威（[11]）。
   - `kiana-coding-agent/src/migrations.rs`：5 个一次性启动迁移改为「有 journal、有报告、失败可见」；只保留 auth.json 与 bin 目录的 fatal 语义（[12]）。
6. **不新建 crate。** 触发抽出的条件（满足任一才考虑 `kiana-storage`）：
   - daemon/desktop host 需要在不依赖 `kiana-coding-agent` 的情况下执行 `status/verify/backup`；
   - 纯类型超过约 2k LOC；
   - 出现无法通过接口隔离的依赖环。
7. **线程与取消。** 迁移/GC/备份默认在 CLI 进程执行；若从 daemon 触发，在会话所属 `tokio::task::LocalSet` 上执行，不把 `!Send` 状态丢到多线程；长 IO 用 async，状态变更仍在本地任务内；所有等待/重试沿调用链传 `CancellationToken`，取消 = 停在可续跑点，不是回滚（与 20 一致，[18]）。
8. **序列化。** `meta/`、备份 manifest、报告、`storage doctor --json` 一律走 `kiana-json`（`stringify` / `format_js_number` / `sort_js_keys`），不直接 `serde_json`；新增/修改格式一律带 `format` 字符串与版本，走版本化迁移（[2] 与 CLAUDE.md #3）。
9. **CLI 退出码。** `0` 成功；`2` 参数/策略错误；`3` 需要人工干预（`Dirty`、悬挂不可修复、hold 阻止删除、备份未验证）；`4` 配额不足/磁盘满；`5` 版本不兼容（权威存储遇到更新版本）。与现有 CLI 的 `3` 语义保持一致（02 已使用）。
10. **观测。** 所有命令输出稳定 JSON（可选人类可读）；事件写入 `storage` 审计流：`MigrationStarted/Finished/Failed`、`QuotaWatermark`、`WriteRefused`、`GcMarked/Collected`、`RestoreStarted/Finished`、`VerifyResult`、`Tombstoned`、`HoldReviewOverdue`。

**理由**

- `kiana-durable` 已经是文档语义与存储抽象的所在地（[13][9]），registry/lifecycle 类型天然属于它；CLI 与多存储编排需要所有存储 crate，只能放在上层二进制 crate；20 的先例也是「先增强现有 crate，不新建」（[18]）。
- 现有代码已经有可复用的正确模式（memory 的 temp+fsync、JSONL 的 commit marker、durable_store 的 flock），把它们统一比新造一套便宜。

**依据**

[5][6][7][8][9][10][11][12][13][18][2]。

**反面证据与应对**

- 反面：`kiana-durable` 变大、编译变慢。应对：新模块只放纯类型与静态表，feature-gate；超过阈值再抽 `kiana-storage-types`。
- 反面：让每个存储实现 trait 侵入大。应对：第一版只覆盖 work/session/background/memory/config/evidence；其他存储先只声明 descriptor，GC/backup 逐步接入；未实现的 trait 返回 `Unsupported` 并在 status 中显示。
- 反面：CLI 放 `kiana-coding-agent` 与 daemon 重复。应对：先做库 API，CLI 是薄封装；daemon 后续直接调用库，不复制逻辑。
- 反面：修改现有存储会引入回归。应对：所有改动带兼容测试；先跑单 crate nextest，再跑 `storage` 集成测试；`scripts/check_comment_only_diff.py` 之类的约束不适用于代码改动，但需保持 `kiana-json` 字节稳定测试。

**被否决的备选**

- **新建 `kiana-lifecycle` 全能 crate**：会反向依赖所有存储，形成环。
- **把 registry 放 `kiana-config`**：config 是配置存储之一，不应成为元注册表。
- **用脚本/Python 做迁移编排**：不可类型检查、不可测试、与锁/取消语义脱节。
- **把 GC 做成独立 daemon**：当前单机单用户，过度设计。
- **在线迁移、不做写屏障**：旧代码会写入旧 schema。

### D10 备份默认排除凭据；恢复默认不动凭据；敏感数据边界写死

**决策**

1. `backup` 默认排除：`auth.json`、`mcp-auth.json`、任何 `*.lock`、socket、临时文件、`meta/quarantine/`、`*.reclaim`、备份目录自身。manifest 的 `excluded[]` 必须列出每个被排除路径与原因（`credential` / `lock` / `ephemeral` / `quarantine`）。
2. `--include-credentials` 是显式开关；启用时：
   - 在 stderr/UI 显示「备份将包含凭据，目标位置必须受保护」；
   - 备份目录权限强制 0700，文件 0600；
   - manifest 标记 `contains_credentials: true`；
   - `restore` 默认仍不覆盖现有凭据，除非 `--restore-credentials`。
3. `restore` 默认 `--keep-credentials`：恢复业务数据，但保留当前 root 的 `auth.json`/`mcp-auth.json`；只有显式 `--restore-credentials` 才从备份恢复。这样从旧备份恢复不会把过期凭据写回。
4. 不做应用层加密（不新增密码学依赖，依赖版本已 pin）。备份到外部时必须放在加密卷/受保护位置；文档与 CLI 明确说明。若未来需要内置加密，走 ADR 与依赖评审，不在本模块偷偷引入。
5. 记忆与证据可能含个人信息：默认纳入备份（它们是用户数据），但 `manifest` 标记 `contains_personal_data: true`；`--exclude-memory`/`--exclude-evidence` 可选。删除请求（D5）必须在备份索引中记录，避免下次备份复活已删除对象。
6. 输出/日志中不打印凭据；`storage status` 只显示文件存在性与大小，不显示内容或 token 前缀。

**理由**

- 凭据是最容易被备份泄露的数据；默认排除是最小惊讶原则。`auth.json` 的存储与锁已有专门实现（[15]），本模块不应复制其内容。
- 恢复旧凭据会把用户已经轮换的 token 写回，造成安全回退；默认保留当前凭据更安全。
- 当前没有对象级加密，宣称「加密备份」会误导；明确边界比假装安全更好。

**依据**

[15][18][48][49][2]。

**反面证据与应对**

- 反面：排除凭据会让「整机恢复」后需要重新登录。应对：这是有意的安全取舍；`storage status` 提示恢复后需重新认证；提供 `--include-credentials` 给明确知道风险的用户。
- 反面：用户可能把未加密备份放到云盘。应对：CLI 首次备份到非本地/非加密路径时警告；manifest 标记 `contains_credentials`/`contains_personal_data`；文档说明。
- 反面：不加密可能不满足某些合规要求。应对：本模块不宣称合规；需要合规时由外部加密卷/密钥管理承担，列入未解决风险。
- 反面：排除规则可能漏掉新的凭据文件。应对：凭据文件清单由 kiana-config 提供（单一来源），新增凭据文件必须同时更新排除测试；`backup verify` 检查 `excluded` 是否覆盖清单。

**被否决的备选**

- **默认备份全部文件**：泄露风险不可接受。
- **内置自制加密**：没有经过评审的密码学实现比不加密更危险。
- **恢复默认覆盖凭据**：会造成 token 回退。
- **把凭据排除逻辑散落在各存储**：容易漏；必须由 kiana-config 提供清单，本模块统一执行。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 以下是接口草图，不是最终实现；所有落盘/协议 JSON 必须走 `kiana-json`，所有时间戳为 `i64` 毫秒（UTC），所有 ID 为稳定字符串或 UUID。

### 注册表与版本门

```rust
// kiana-durable::schema

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StoreKind {
    WorkLedger,
    BackgroundTasks,
    SessionJsonl,
    Evidence,
    Acceptance,
    Memory,
    Config,
    AgentWriteLedger,
    ContinuityState,
    Telemetry,
    // 扩展存储必须在此登记；插件不能新增枚举值
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StoreClass { Authoritative, Derived, Ephemeral, Config }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompatMode { Backward, BackwardTransitive, Full, Forward, None }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DowngradePolicy {
    Reject,
    ReadOnly,
    Lossy { warning: &'static str },
}

pub struct StoreDescriptor {
    pub kind: StoreKind,
    pub owner_module: &'static str,
    pub class: StoreClass,
    pub current_version: u32,
    pub min_readable: u32,
    pub min_writable: u32,
    pub compat: CompatMode,
    pub upgrade_order: u32,
    pub downgrade: DowngradePolicy,
    pub version_source: VersionSource, // BodyField(&'static str) | StampOnly
}

pub struct SchemaRegistry {
    descriptors: &'static [StoreDescriptor],
    supported_epochs: &'static [EpochId],
}

impl SchemaRegistry {
    pub fn current() -> &'static SchemaRegistry;
    pub fn descriptor(&self, kind: StoreKind) -> &'static StoreDescriptor;
    pub fn epoch_for(&self, versions: &BTreeMap<StoreKind, u32>) -> Epoch;
    pub fn open_check(
        &self,
        kind: StoreKind,
        actual_version: u32,
        stamp_state: StoreState,
        root_epoch: &EpochId,
    ) -> Result<OpenMode, SchemaError>;
    pub fn plan_migration(
        &self,
        from: &Epoch,
        to: &Epoch,
    ) -> Result<MigrationPlan, SchemaError>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    ReadWrite,
    ReadOnly { reason: ReadOnlyReason },
    Refuse { reason: RefuseReason },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StoreState { Active, Migrating, Dirty }
```

### 版本戳与迁移日志

```rust
// kiana-durable::lifecycle

pub struct StoreStamp {
    pub kind: StoreKind,
    pub version: u32,
    pub state: StoreState,
    pub updated_at_ms: i64,
}

pub struct StampsFile {
    pub format: &'static str,        // "kiana.stamps.v1"
    pub epoch_id: EpochId,
    pub previous_epoch: Option<EpochId>,
    pub stores: BTreeMap<StoreKind, StoreStamp>,
    pub last_plan: Option<String>,
    pub hash: [u8; 32],
}

pub struct MigrationPlan {
    pub plan_id: String,             // sha256(canonical plan without id)
    pub from_epoch: EpochId,
    pub to_epoch: EpochId,
    pub steps: Vec<MigrationStep>,
    pub preconditions: Vec<Precondition>,
    pub estimated_total_bytes: u64,
    pub compensation: CompensationPolicy,
}

pub struct MigrationStep {
    pub step_id: String,
    pub store: StoreKind,
    pub from_version: u32,
    pub to_version: u32,
    pub strategy: StepStrategy,      // Expand | Backfill | Switch | Contract | Rebuild
    pub backup_required: bool,
    pub estimated_bytes: u64,
    pub idempotency_key: [u8; 32],
}

pub enum CompensationPolicy {
    ForwardFixOnly,
    RestoreSnapshot { backup_ref: BackupRef },
}

pub struct MigrationJournalLine {
    pub seq: u64,
    pub plan_id: String,
    pub step_id: Option<String>,
    pub event: JournalEvent,         // Started | StepDone | StepFailed | Skipped | Finished | Aborted
    pub at_ms: i64,
    pub details: JsonObject,
    pub prev_hash: [u8; 32],
    pub hash: [u8; 32],
}
```

### 保留、根闭包与删除

```rust
// kiana-durable::lifecycle

pub struct RetentionStamp {
    pub retain_until: Option<i64>,
    pub hold: Option<LegalHold>,
    pub basis: RetentionBasis,       // Policy(owner) | UserRequest | LegalHold | Migration
}

pub struct LegalHold {
    pub authority: String,
    pub reason: String,
    pub scope: HoldScope,
    pub created_at_ms: i64,
    pub review_at_ms: i64,
}

pub enum RetentionEventKind {
    SetRetainUntil { until_ms: i64 },
    ExtendRetainUntil { until_ms: i64 },
    SetHold(LegalHold),
    ReleaseHold { authority: String, reason: String },
    RequestDelete { reason: DeleteReason, request_id: String },
    Marked { grace_until_ms: i64 },
    Collected { bytes: u64 },
    Tombstoned(Tombstone),
}

pub struct RetentionEvent {
    pub seq: u64,
    pub target: ObjectRef,
    pub kind: RetentionEventKind,
    pub actor: Actor,
    pub at_ms: i64,
}

pub enum ObjectRef {
    Work { work_uid: String, revision: Option<u64> },
    Digest { sha256: [u8; 32], kind: BlobKind },
    Session { session_id: String },
    Document { store: StoreKind, doc_id: String },
}

pub trait PinRoot {
    /// 返回该 owner 认为不可回收的根对象；GC 从这里出发求闭包。
    fn pin_roots(&self, ctx: &GcCtx) -> Result<Vec<PinEdge>, StorageError>;
}

pub struct PinEdge {
    pub from: ObjectRef,
    pub to: ObjectRef,
    pub reason: PinReason,
}

pub struct GcPlan {
    pub plan_id: String,
    pub roots: Vec<ObjectRef>,
    pub candidates: Vec<GcCandidate>,
    pub pinned: Vec<PinEdge>,
    pub estimated_bytes: u64,
    pub watermark: Watermark,
}

pub struct GcCandidate {
    pub target: ObjectRef,
    pub reason: GcReason,            // RetentionExpired | Unreferenced | OrphanedTemp
    pub marked_at_ms: i64,
    pub grace_until_ms: i64,
}

pub struct Tombstone {
    pub target: ObjectRef,
    pub digest: Option<[u8; 32]>,
    pub deleted_at_ms: i64,
    pub reason_code: DeleteReason,
    pub request_id: Option<String>,
}
```

### 配额

```rust
pub struct QuotaPolicy {
    pub soft_pct: u8,        // 85
    pub high_pct: u8,        // 92
    pub critical_pct: u8,    // 97
    pub min_free_bytes: u64, // max(2 GiB, 5%)
    pub reserve_bytes: u64,  // max(512 MiB, 5% of used)
    pub stores: BTreeMap<StoreKind, StoreBudget>,
}

pub struct StoreBudget {
    pub soft_bytes: u64,
    pub hard_bytes: u64,
    pub max_files: Option<u64>,   // inode 预算
}

pub enum Watermark { Normal, Soft, High, Critical }

pub struct QuotaDecision {
    pub allow: bool,
    pub slowdown: Option<Duration>, // 高水位时对非关键写的限速
    pub refuse: Option<QuotaError>, // QuotaExceeded { store, watermark, available }
}

pub fn admit_write(
    usage: &Usage,
    policy: &QuotaPolicy,
    request: &WriteRequest,
) -> QuotaDecision;
```

### 备份与恢复

```rust
pub struct BackupManifest {
    pub format: &'static str,        // "kiana.backup.v1"
    pub root_id: String,
    pub epoch_id: EpochId,
    pub created_at_ms: i64,
    pub binary_version: String,
    pub objects: Vec<BackupObject>,
    pub excluded: Vec<ExcludedPath>,
    pub contains_credentials: bool,
    pub contains_personal_data: bool,
    pub chain_prev: Option<[u8; 32]>,
    pub total_hash: [u8; 32],
}

pub struct BackupObject {
    pub path: String,                // 相对 root
    pub store: StoreKind,
    pub kind: ObjectKind,            // Jsonl | Sqlite | Blob | Config | Meta
    pub size: u64,
    pub sha256: [u8; 32],
    pub store_version: u32,
}

pub struct VerifyReport {
    pub ok: bool,
    pub objects_checked: u64,
    pub bytes_checked: u64,
    pub issues: Vec<VerifyIssue>,
    pub checked_at_ms: i64,
}

pub trait SnapshotSource {
    fn descriptor(&self) -> &'static StoreDescriptor;
    fn quiesce(&self, ctx: &SnapshotCtx) -> Result<QuiesceGuard, StorageError>;
    fn snapshot(&self, guard: &QuiesceGuard) -> Result<Vec<BackupObject>, StorageError>;
    fn restore(&mut self, objects: &[BackupObject], ctx: &RestoreCtx) -> Result<(), StorageError>;
}

pub trait LifecycleStore: SnapshotSource {
    fn stamp(&self) -> Result<StoreStamp, StorageError>;
    fn verify(&self, deep: bool) -> Result<VerifyReport, StorageError>;
    fn pin_roots(&self, ctx: &GcCtx) -> Result<Vec<PinEdge>, StorageError>;
    fn collect(&mut self, plan: &GcPlan) -> Result<CollectReport, StorageError>;
    fn compact(&mut self, budget: &CompactBudget) -> Result<CompactReport, StorageError>;
}
```

### CLI 与退出码

```text
kiana storage status   [--root <id>] [--json]
kiana storage doctor   [--all] [--repair] [--yes] [--json]
kiana storage verify   [--store <kind>] [--deep] [--json]
kiana storage migrate  --plan|--apply|--resume|--abort [--root <id>] [--json]
kiana storage backup   --scope session|work|root [--target <dir>] [--include-credentials]
kiana storage restore  --backup <dir> --verify-only|--apply [--keep-credentials]
kiana storage gc       --dry-run|--apply [--root <id>] [--json]
kiana storage compact  [--root <id>] [--budget <bytes>]
kiana storage retention list|set|hold|release|delete [--json]

退出码：0 成功；2 参数/策略错误；3 需要人工（Dirty/悬挂/hold/未验证备份）；
        4 配额不足；5 版本不兼容（权威存储遇到更新版本）。
```

## 与其他模块的接口

| 模块 | 本模块提供 | 对方提供 |
|---|---|---|
| 02 work-ledger | `StoreDescriptor`（`work-ledger`）、epoch/stamp、迁移 journal、root 快照、`PinRoot`（未归档 Work + Accepted）、外部迁移快照与 restore 编排 | Work header 状态机、`work_uid` 权威、v1→v2 迁移实现、Accepted 证据 pin 策略、迁移的 expand/contract 步骤 |
| 15 receipt-evidence | GC 调度与删除顺序、配额事件、备份 manifest 收录、tombstone 解释接口 | 内容寻址证据存储、`PINNED→RETIRING→DELETING→COLLECTED` 状态机、pin/refcount、`kiana.evidence-export.v1`、永久 tombstone |
| 16 acceptance-gate | 验收记录的 pin 根、`explain_acceptance` 的存储侧数据、`Accepted` 写入时的 digest 存在性检查 | 验收语义、criteria hash、验收结果不可回滚的约束 |
| 20 recovery-failure | `MetaLock`/`Migrating`/`Dirty` 的可见性、crash-only 的 journal 语义、损坏隔离钩子、配额故障注入接口 | 运行时恢复、在途 Run 对账、effect log/outbox、ENOSPC/部分写故障注入、`CancellationToken` 语义 |
| 03 conversation-focus / 12 context-compiler | 派生投影的 `Derived` 分类与重建；context checkpoint 的保留/GC 根 | focus/scope 的语义、投影生成、checkpoint 内容 |
| 08 worker-runtime / background | background task 的版本门、配额、崩溃隔离 | 任务状态机、输出配额、`BackgroundTaskRecord` 迁移 |
| 11 budget-governor | 存储配额与 token 预算的分界；统一事件 | token/费用预算、降级策略 |
| 18 trust-boundary | 凭据排除清单、备份权限、hold 的 authority 记录 | 凭据文件清单、trust store 位置、权限模型 |
| 14 workspace-environment | workspace root 的注册与 root 级备份（可选）；`AgentWriteLedger` 的 fsync/损坏修复 | workspace 生命周期、Git 状态、文件写入语义 |
| 22 eval-and-gates | 可复现的 storage 场景与指标、gate 证据 | 评测框架、gate 契约、报告格式 |
| audit-trace（规划中） | 迁移/备份/删除/配额事件的稳定事件流与 hash 链 | 审计事件格式、外部锚定、不可否认 |
| identity-continuity（规划中） | 删除后 tombstone 与身份保持、恢复时的身份不重编号 | 业务删除权语义、身份延续规则 |
| memory-rag（规划中） | memory 4 个格式版本的注册、索引重建、配额 | memory 正文语义、索引结构、用户可见的删除 |

### 事件与错误约定

- 所有跨模块事件使用 `StorageEvent` 枚举，带 `root_id`、`seq`、`at_ms`、`store`、`reason_code`；落盘走 `kiana-json`。
- 错误类型（typed，不吞）：`SchemaError::{NewerThanKnown, UnknownEpoch, MissingMigration, VersionDrift}`、`StorageError::{Corrupt, DurabilityFailure, MigrationInProgress, ReadOnlyDegraded, Unsupported}`、`QuotaError::QuotaExceeded`、`BackupError::{VerifyFailed, Unverified, EpochIncompatible}`、`GcError::{Pinned, HoldActive, GraceNotElapsed}`。
- 任何「拒绝写」都必须带 `store`、`watermark`/`version`、`available`、`policy` 与可操作建议；不允许只返回 `io::Error`。
- 取消：所有长操作接受 `CancellationToken`；取消后必须留下可续跑的 journal 状态，不得留下「看起来成功」的半成品。

## Kiana 现状差距与落地切入点

### 现状与差距

| # | 现状（locator） | 差距 | 动作 |
|---|---|---|---|
| G1 | Work 账本 `DocDefinition` version 1，初始 payload `version: 2`；`records` 与 `works` 双写；`legacyBackup` 内联（[5]） | 版本双重表达、迁移元数据随文档、无外部备份、无清理 | `WORK_DOC` 版本对齐；`legacyBackup` 移到 D2/D4 外部快照；读侧校验 body version |
| G2 | `ensure_works_migrated` 只在写事务里惰性执行；读路径不迁移（[5]） | 旧数据在只读场景下不迁移；v1/v2 长期并存 | 迁移改为显式 `storage migrate` + 写屏障；读路径只做版本门与 `Dirty` 提示 |
| G3 | `check_record_version` 只比较存储记录版本与 `DocDefinition`，不校验 body `version`（[13]） | 「定义版本」与「文档内容版本」两套语义 | registry 的 `version_source` 明确指定；body version 作为自检，漂移进 `Dirty` |
| G4 | 后台任务新增 `Queued`、`AllowUnverified` 枚举，无版本 bump；`BackgroundTaskRecord.version` 读侧不校验（[7]） | 旧二进制解码新枚举会失败；版本字段形同虚设 | `#[serde(other)]` 或版本门；读侧校验；把枚举变更纳入 registry |
| G5 | `AgentWriteLedger::save` 无 fsync；`load` 对任何错误/workdir 不匹配返回空（[6]） | 崩溃可能丢账本；损坏静默失忆 | P0：fsync file+parent；`load` 返回 `Corrupt`/`WorkdirMismatch`；doctor 可见 |
| G6 | 会话 JSONL 有 v1→v2→v3 迁移、预迁移备份、`sessions doctor`（[10]） | 只覆盖 session；无 epoch/stamp；doctor 不覆盖其他存储 | 保留实现，接入 registry；`sessions doctor` 委托 `storage doctor --all` |
| G7 | durable JSONL 有 commit marker/poison/reclaim/截断未确认尾部（[9]） | 无每文档校验和；无 epoch；`poison` 后需要重启 | 接入 lifecycle；增加每文档快照 hash（可选）；poison 映射为 `Corrupt` |
| G8 | memory 有 4 个独立 `FORMAT_VERSION`、temp+fsync、`.bak` 拒绝覆盖、`FileLock`（[11]） | 版本未注册；索引/摘要未标为派生；无 root 级 GC | 登记版本；索引/摘要 `Derived`；正文 `Authoritative`；接入 pin 根 |
| G9 | 启动时 5 个一次性迁移，大部分静默忽略失败（[12]） | 无 journal、无报告、失败不可见 | 加 journal 与汇总报告；保留 auth/bin 的 fatal 语义；其余失败进入 doctor |
| G10 | `durable_store` 有 `owner.json`/`owner.lock`/`OPEN_SESSIONS`（[8]） | 无 schema/epoch 字段；无 root 级锁 | `owner.json` 加 `schema_epoch`；`MetaLock` 复用 flock 模式 |
| G11 | 证据内联于 `WorkResult.evidence`（[15] 的现状） | 无独立存储、无 pin、无 GC | 等 15 落地；本模块先提供 manifest/GC/tombstone 接口 |
| G12 | 只有 memory 的 `max_total_bytes = 2,000,000`（[11]） | 无全局配额、无 inode 监控、无预留 | D6 的 quota policy 与 `storage status` |
| G13 | 无备份/恢复/verify 工具；只有一次性迁移与 `.bak` | 无法证明可恢复 | D4 的 backup/restore/verify + drill |
| G14 | 无 legal hold/tombstone/删除请求记录 | 删除后无法解释验收；无法阻止误删 | D5 的 retention 登记簿与 GC |
| G15 | doctor 只覆盖 session 文件（[10]） | 其他存储损坏无统一入口 | `storage doctor --all`，稳定 JSON |
| G16 | 配置/凭据无统一版本字段（[15]） | 配置格式变更无法登记 | 把 config 文件纳入 registry（`Config` class），版本写在文件内或 stamp；凭据排除清单由 kiana-config 提供 |

### 落地切入点（milestones）

1. **M0（正确性止血，1–2 周）：** G5（ledger fsync + 损坏可见）、G4（后台枚举版本门）、G1/G3（Work body version 自检）；`storage doctor --all` 只读骨架；registry 静态表 + `schema.lock`。验收：单 crate nextest + 故障注入测试；不改任何现有数据格式。
2. **M1（迁移编排）：** `meta/` 布局、stamps、migration journal、`MetaLock`、`plan/apply/resume`；先把 Work 账本的 `legacyBackup` 外置为迁移快照（与 02 D8 合并）；session/background 接入版本门。验收：迁移崩溃注入矩阵 100% 可续跑；写屏障生效；旧二进制拒绝新版本。
3. **M2（备份/恢复）：** `backup/verify/restore`、manifest、sha256、restore drill；默认排除凭据；SQLite 用 backup API；root 快照。验收：restore drill 通过率 100%；恢复后身份与 canonical dump 一致。
4. **M3（配额与损坏）：** quota policy、水位事件、write 前准入、compact、quarantine、`storage verify --deep`。验收：水位注入 + ENOSPC 故障注入；关键存储拒绝写、派生先牺牲。
5. **M4（保留与 GC）：** retention 登记簿、pin 根、`mark/grace/collect`、tombstone、`explain_acceptance`；与 15 的 pin 状态机对齐。验收：随机引用图 0 误删；hold 阻止删除；删除后验收可解释。
6. **M5（评测与门禁）：** 接入 22 的 gate；跑完整 fault matrix；把 storage 指标纳入发布门禁。

**落地 crate 结论：** 不新建 crate。`kiana-durable` 增加 `schema`/`lifecycle`/`backup` 三个纯模块；编排放 `kiana-coding-agent/src/storage/`；各存储 crate 实现 `SnapshotSource`/`LifecycleStore`；CLI 为 `kiana storage`。抽出 `kiana-storage` 的条件见 D9.6。

## 验证与评测

### 确定性测试（每条都可复现、可失败）

| # | 测试 | 构造 | 断言 |
|---|---|---|---|
| T1 | schema 版本门 | 旧/新二进制 × 旧/新数据根 × 权威/派生 | 权威旧二进制遇新数据必须 `Refuse`；派生可 `Rebuild`；0 次静默写 |
| T2 | epoch 兼容集 | 构造 `supported_epochs` 之外的数据根 | `open_check` 返回 `UnknownEpoch`；doctor 只读；不创建新文件 |
| T3 | 迁移崩溃注入 | 在每步 `Started/StepDone/Finished` 前后 kill；覆盖 N 个步骤 × M 个断点 × 随机种子 | resume 后 stamps `Active`；无 Accepted 记录丢失；重复 apply 幂等（同一 plan 两次结果 hash 相同） |
| T4 | 写屏障 | 迁移中打开会话写 | 返回 `MigrationInProgress`；磁盘无半行/半文档；迁移后 verify 通过 |
| T5 | journal 尾部损坏 | 截断最后一行 / 翻转一字节 / 中间行损坏 | 尾部损坏可恢复到最后一个有效行；中间损坏 fail-closed；不误判为成功 |
| T6 | 备份校验 | 修改一个对象字节 / 删除对象 / 改 manifest hash | `verify` 精确报出对象路径；`restore` 拒绝；退出码 3 |
| T7 | 恢复演练 | 用 golden 数据集做 root 快照 → 恢复 | 恢复后 Work 账本/证据/session 的 canonical JSON dump 与源一致；`work_uid`/`session_id`/digest 不变 |
| T8 | 恢复现场保留 | 恢复时故意让展开失败 | 原 root 改回原名；quarantine 保留；无数据丢失；错误码 3 |
| T9 | 外部副作用对账 | 模拟 effect log 中已发送但备份前未落账的请求 | 恢复后 `ExternalDiverged` 列表包含该项；不自动重放；`explain` 可见 |
| T10 | GC 根闭包 | 随机生成 Work/evidence/session 引用图（10k 节点），含共享证据与 hold | 0 个被 pin/hold 的对象被 `collect`；不可达对象在宽限期后回收；tombstone 可解释 |
| T11 | 删除权 | 对 Accepted 证据发 `RequestDelete`；对 hold 对象发删除 | 前者进入 `RETIRING` 后回收且 `explain_acceptance` 仍返回 digest+tombstone；后者拒绝并给出 hold 信息 |
| T12 | 配额水位 | 虚拟/临时 FS 填充到 soft/high/critical；inode 耗尽 | soft 触发 slowdown；critical 下权威存储 `QuotaExceeded`；派生先被回收；journal 与 doctor 仍可写 |
| T13 | 损坏检测 | 注入 JSONL 截断、JSON 语法错、SQLite 页损坏、hash 不匹配 | 返回 `Corrupt` 而非空；quarantine 含原始字节；派生重建内容一致；权威无备份时 `ReadOnlyDegraded` |
| T14 | 持久性故障 | 在 `fs::write`/`fsync`/`rename` 注入失败（含父目录 fsync 失败） | `save` 返回 `DurabilityFailure`；崩溃模拟后文件要么旧要么新，绝不 0 字节 |
| T15 | 凭据边界 | root 备份默认运行；再 `--include-credentials` | 默认 manifest `excluded` 含 auth/mcp-auth 且文件不存在；显式开关时权限 0700/0600 且标记 `contains_credentials` |
| T16 | 保留登记簿 | 事件乱序、重复、重启后重放 | 有效状态幂等；`retain_until` 只能延长；hold 解除需 authority；登记簿损坏按「未设置 = 永久」保守处理 |

**故障注入方式：** 在 `kiana-durable` 的 `Storage` 包装层注入 ENOSPC、EIO、部分写、fsync 失败、rename 失败、延迟；用虚拟时钟测试 TTL/宽限期；用 `#[cfg(test)]` 或 feature gate，生产路径零成本。与 20 的 F7/F8 共用注入框架（[18]）。

### 评测指标（可量化、绑定配置）

| 指标 | 定义 | 目标（首版） |
|---|---|---|
| `migration_resume_rate` | 故障注入矩阵中，能从任意断点恢复且不丢 Accepted 的比例 | 100% |
| `migration_idempotency` | 同一 plan 重复 apply 产生相同 canonical 数据 hash 的比例 | 100% |
| `restore_drill_pass_rate` | 最近 7 个备份中通过 full drill 的比例 | 100%（`partial-drill` 不计） |
| `restore_identity_preservation` | 恢复后 ID 集合与备份一致的比例 | 100% |
| `gc_false_collect` | 随机引用图中被 pin/hold 却被回收的对象数 | 0（10k 节点 × 100 图） |
| `gc_reclaim_ratio` | 不可达对象字节被回收的比例 | ≥ 30% |
| `corruption_detection_recall` | 5 类种子损坏被检出的比例 | 100% |
| `corruption_false_positive` | 正常数据被误报损坏的比例 | < 1% |
| `quota_false_refusal` | Normal 水位下正常写入被拒的比例 | < 1% |
| `critical_preservation` | critical 水位后 Accepted/audit/journal 仍可读写的比例 | 100% |
| `acceptance_explainability` | 删除证据后，验收仍能返回 digest+tombstone 的比例 | 100% |
| `storage_overhead` | `meta/` + journal 占 root 的比例；verify/GC 对交互 p95 的影响 | meta < 1%；p95 影响 < 5% |
| `backup_rpo` | 默认备份间隔内的最大可丢失窗口 | ≤ 24h（迁移前为 0） |
| `restore_rto` | 1 GiB root 在参考机器上的恢复时间 | < 5 min |

**评测场景（接入 22）：**

- S1：旧二进制打开新数据根，必须拒绝且给出回滚指引；
- S2：迁移中途 kill，重启 daemon 后自动进入 `Dirty`，`storage status` 明确显示下一步；
- S3：磁盘填满到 critical，用户仍能保存一个 Work 的验收（因为 journal/acceptance 有预留），但不能写新的大证据；
- S4：删除一个 Work 的证据后，`explain_acceptance` 仍能解释；
- S5：从 7 天前备份恢复，外部 Git 副作用被标记为 divergence；
- S6：一个 SQLite/JSONL 文件损坏，doctor 隔离并用备份恢复，其他存储不受影响。

**门禁：** 上述指标与 T1–T16 中标记为 P0 的用例必须进入 22 的 gate（`G-storage-1..5`）；任何一项失败不得发布。评测报告必须记录二进制版本、数据根 epoch、故障注入种子与耗时，禁止只给汇总通过率（与用户「不能用历史回归总数替代真实入口证据」一致，[4]）。

## 未解决风险

1. **R1 没有跨存储事务。** 迁移可能停在部分完成状态；本模块只保证可续跑、可读、可诊断，无法保证「要么全新要么全旧」。需要 22 的门禁持续证明「部分完成状态可恢复」。
2. **R2 外部副作用不可回滚。** 恢复只能标记 divergence；用户可能面对「本地回到过去、外部仍是现在」的现实。需要 identity-continuity/audit-trace 共同定义业务补偿。
3. **R3 本地文件系统的静默损坏与恶意改写超出本模块能力。** checksum 只能检测，单副本不能修复；依赖备份与外部存储。
4. **R4 legal hold 的合法性与 authority 无法由本模块校验。** hold 可能被滥用为永不删除；只能通过 review 与审计暴露，不能自动裁决。
5. **R5 永久 tombstone 与数据最小化存在张力。** 10 年默认值是工程折中，不是法律意见；需要产品/法务确认。
6. **R6 配额阈值与预算分配是启发式。** 真实工作负载可能误拒或误回收；需要遥测调参与用户可配置。
7. **R7 restore drill 成本高。** 低磁盘时只能 partial drill，覆盖不足；备份「已验证」的置信度会下降。
8. **R8 epoch 机制仍依赖发布纪律。** 如果发布流程手工拼 epoch、跳过 `schema.lock` 或绕过迁移测试，组合爆炸会回归；需要 CI 与评审双保险。
9. **R9 现有兼容债。** Work ledger 的 `legacyBackup`、background 的新枚举、旧二进制回滚窗口（`v1.1-baseline`，[2]）都需要旧版本配合；迁移期间用户可能无法使用旧版本。
10. **R10 本模块的 epoch 审批模型是自创的。** 没有找到单机产品跨存储注册表的公开先例（见附录 A），实践效果需要至少一个发布周期验证。
11. **R11 备份不含凭据、也不内置加密。** 用户若把备份放到明文位置，个人信息/证据可能泄露；只能靠默认排除与警告，不能强制。
12. **R12 观测数据与删除权的交叉。** 事件流中可能含用户内容；audit-trace 与 identity-continuity 落地前，`RequestDelete` 无法覆盖所有派生副本。
13. **R13 迁移/GC 与 daemon 并发。** 当前 CLI 与 daemon 可能同时运行；`MetaLock` + owner.lock 扫描能挡住大部分，但如果 daemon 在迁移开始后才打开存储，需要靠 `Migrating` 状态与 epoch 检查兜底；需要专项并发测试。
14. **R14 `meta/` 是单点。** `meta/` 损坏且备份不可用时，整 root 的版本状态不可判定；只能隔离 + 人工重建。备份必须包含 `meta/`，但用户可能只备份业务目录。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| [1] | Kiana `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §1（身份）、§2（v2 布局）、§7（W1–W6）、§8（迁移与回滚）、§11（实现状态） | 已核实 | D1/D2/D3/D4/D5 |
| [2] | Kiana `docs/implementation/kiana-v1/MIGRATION-AND-COMPATIBILITY.md` §1（兼容层）、§2（v1→v2 与降级契约）、§3（Session/Fork/Import）、§5（测试矩阵）、§7（回滚策略，`v1.1-baseline` = `f902564`） | 已核实 | D1/D2/D4/D9 |
| [3] | Kiana `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` §3（Work/Run 生命周期）、§7（生命周期区分） | 已核实 | D1/D4/D5 |
| [4] | Kiana `Kiana_Work_设计想法总览.md` §1（用户方向）、§4（历史规格与实现建议）、§5（未定问题）、§6（证伪方式） | 已核实 | 全篇，尤其 D4/D5 与评测 |
| [5] | Kiana `crates/kiana-session/src/subagent/work_store.rs`：`WORK_RECORD_VERSION` :36；`WORK_DOC` :38-53（`DocDefinition` version 1，payload `version: 2`）；`ensure_works_migrated` :214-255（内联 `legacyBackup` + `migration`）；`mirror_tip` :302；写事务调用 :315/:420/:469/:499 | 已核实 | 现状 G1/G2、D1/D2/D8 |
| [6] | Kiana `crates/kiana-session/src/checkpoint/ledger.rs`：保留常量 :31-33；`load` :130-158（任何错误/workdir 不匹配返回空）；`save` :276-295（temp + rename，无 fsync） | 已核实 | 现状 G5、D7/D8 |
| [7] | Kiana `crates/kiana-session/src/background/journal.rs`：`BackgroundTaskStatus` :30-58（含 `Queued`）；`BackgroundTaskRecord.version` 字段与读侧；`crates/kiana-session/src/background/mod.rs:705-720`（生产写入 `version: 1`） | 已核实 | 现状 G4、D1/D9 |
| [8] | Kiana `crates/kiana-session/src/durable_store.rs`：`OWNER_FILE` :27、`OWNER_LOCK_FILE` :29、`MAX_OWNER_FILE_BYTES` :31、`OPEN_SESSIONS` :38、owner 检查 :101、flock :162-181 | 已核实 | D2/D8/D9 |
| [9] | Kiana `crates/kiana-durable/src/storage/jsonl/storage.rs`：模块语义 :17-86（`main.jsonl` commit marker、poison、`.reclaim`、16 步 open、截断未确认尾部）；poison 定义 :236-261；`fsync` 选项 :277-287 | 已核实 | D2/D7/D8 |
| [10] | Kiana `crates/kiana-session-core/src/session_manager.rs`：`CURRENT_SESSION_VERSION = 3.0` :95；v1→v2→v3 迁移 :2166/:2249；`SessionFileHealth` :2591-2621；`SessionDoctorReport` :2637；`diagnose_session_dir` :2687-2706 | 已核实 | 现状 G6、D1/D7/D9 |
| [11] | Kiana `crates/kiana-memory/src/store.rs`：模块不变量 :3-11（FileLock、temp+fsync+rename、索引最后写、损坏 `.bak` 拒绝覆盖）；`TOMBSTONE_FORMAT_VERSION` :42；`SUMMARY_FORMAT_VERSION` :44；`.bak` :1059-1064；`config.rs:99-110`（`max_total_bytes` 默认 2,000,000）；`index.rs:27`（`INDEX_FORMAT_VERSION`）；`extract.rs:49`（`EXTRACTION_STATE_FORMAT_VERSION`） | 已核实 | 现状 G8/G12、D5/D7/D8 |
| [12] | Kiana `crates/kiana-coding-agent/src/migrations.rs`：模块说明 :1-48（5 个固定顺序一次性迁移、大部分失败被忽略、仅 auth.json 与 bin 目录 fatal、幂等） | 已核实 | 现状 G9、D2/D9 |
| [13] | Kiana `crates/kiana-durable/src/types.rs`：`DocDefinition` :2729；`check_record_version` :3022-3060（只比存储版本与定义版本）；`materialize_document_value` :3065-3095（相等直接返回，更旧调用 `migrate`） | 已核实 | 现状 G1/G3、D1/D8 |
| [14] | Kiana `crates/kiana-session/src/work_context.rs`：`ACTIVE_WORK_CUSTOM_TYPE` :26、`LEGACY_SCOPE_CUSTOM_TYPE` :29、`WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE` :35、`WORK_CONTEXT_POLICY_VERSION = 2` :38、`WorkContextCheckpoint` :110；投影不删除原始 JSONL | 已核实 | 现状、D3/D5 |
| [15] | Kiana `crates/kiana-core/src/config.rs`：`CONFIG_DIR_NAME = ".kiana"` :162-163；`get_agent_dir` :1638；settings/keybindings/models/auth/bin/prompts/sessions 路径 :1652-1696；`crates/kiana-config/src/auth/*`（`auth.json`、`mcp-auth.json`、proper-lockfile） | 已核实 | 现状清单、D10 |
| [16] | 本设计集 `modules/02-work-ledger.md`：D8（expand/migrate/contract、外部 `works-v1.backup.json`、sha256、restore drill）、D9（两阶段 close、Accepted 证据 pin 365d、archived 90d） | 已核实（设计集内部） | D4/D5、接口 |
| [17] | 本设计集 `modules/15-receipt-evidence.md`：D9（内容寻址、per-Work 根、`PINNED→RETIRING→DELETING→COLLECTED`、永久 tombstone、`gc --dry-run/--apply`、24h grace、`kiana.evidence-export.v1`、DBOS 级联删除反例） | 已核实（设计集内部） | D3/D4/D5、接口 |
| [18] | 本设计集 `modules/20-recovery-failure.md`：边界（恢复不是第二状态权威）、D10（先增强 `kiana-session`/`kiana-session-core`，故障注入在 `kiana-durable`）、F7/F8（ENOSPC 故障注入、预留空间） | 已核实（设计集内部） | D6/D7/D9、接口 |
| [19] | Confluent Schema Registry 兼容性文档：`https://docs.confluent.io/platform/current/schema-registry/fundamentals/schema-evolution.html`（旧 URL 已重定向到此处）；默认 `BACKWARD` 非传递；稀疏版本需 `BACKWARD_TRANSITIVE`；升级顺序由兼容方向决定 | **修正**：旧链接会重定向；不能引用旧路径 | D1 |
| [20] | Kubernetes CRD versioning 文档：`served` / `storage` / `status.storedVersions`；同一时刻单一 storage 版本；转换 webhook | 已核实 | D1 |
| [21] | 本地参考实现 `reference_project/cognee/cognee/modules/migrations/migration.py`：`head_revision` :116-120；`pending_migrations` :122-155（未知 stored revision → 空列表 + WARNING，与 Alembic 报错相反）；不可变 slug revision、单 head、每数据集 stamp、全局迁移锁、import manifest | 已核实（抽查 :110-145） | 对比表、D1/D2 |
| [22] | 本地参考实现 `reference_project/dbos/.../_migration.py`：双迁移表、advisory lock、锁后重读版本、只对派生存储容忍更新版本、`SHARED_MIGRATION_BASE = 100`；DBOS 级联删除顺序（status 先、payload 无外键） | 已核实 | 对比表、D1/D2/D3 |
| [23] | 本地参考实现 `reference_project/codex/codex-rs/state/src/runtime/recovery.rs:1-45`（按库隔离 corruption、`.bak` 备份、`collect_runtime_db_backups`）；迁移器按 store 注册、`ignore_missing`、已知版本校验和；回填 watermark + lease + 指纹跳过；派生索引读时修复；日志分区配额约 10 MiB、64 MiB/25% 回收阈值、分批回收 | 已核实（抽查 recovery.rs） | 对比表、D2/D6/D7 |
| [24] | 本地参考实现 `reference_project/langfuse/worker/src/backgroundMigrations/backgroundMigrationManager.ts`：迁移行状态机、15 秒心跳、60 秒租约、`envGate`；删除顺序外部字节先删、指针最后删、级联无上界 | 已核实（抽查 :25-60） | 对比表、D2/D3 |
| [25] | 本地参考实现 `reference_project/mastra/packages/core/src/storage/retention.ts`：`Duration` 类型（`30d`/`12h`/毫秒）；未设置 = 永久；anchor 时间；`batchSize` 默认 1000；`prune()` 只删行、不回收磁盘 | 已核实（抽查 :15-60） | 对比表、D5/D6 |
| [26] | Temporal archival 文档：`https://docs.temporal.io/temporal-service/archival`；Archival 为实验性；异步归档最多 5 分钟重叠；读侧去重键需含 `(work_uid, run_id, revision)` | **修正**：canonical URL 为 `/temporal-service/archival`；不能把归档当备份 | 反面证据、D4 |
| [27] | AWS S3 Object Lock 文档：每对象版本同时有 retention 与 legal hold；compliance 模式不可缩短；简单 DELETE 产生 delete marker 并返回 200；版本级 DELETE 对锁定版本返回 403 | 已核实 | D3/D5/D4 |
| [28] | Apache Kafka 文档 / KIP-112：tombstone `delete.retention.ms = 86400000`、`retention.ms = 604800000`、`retention.bytes = -1`、`min.cleanable.dirty.ratio = 0.5`；KIP-112 记录单块盘写满拖倒 broker | 已核实 | D3/D5/D6 |
| [29] | Git `git-gc` 文档：默认只 prune 两周前不可达对象；外部保存的 hash 不是 ref；`gc.recentObjectsHook` 可保护对象 | 已核实 | D5 |
| [30] | Nix 手册（store / garbage collection）：内容哈希寻址；generation 链接作为 GC 根；`nix-collect-garbage` 只删不可达路径；无显式删除单个 store path 的一等操作 | 已核实 | D5 |
| [31] | restic 文档（forget / prune）：`forget` 与 `prune` 分离；`--max-unused 5%`；prune 锁仓库；prune 后建议 `check` | 已核实 | D4/D5 |
| [32] | RFC 9162（Certificate Transparency v2，2021，Experimental，Obsoletes RFC 6962）：叶/节点哈希域分离 0x00/0x01；MMD；一致性证明长度 ≤ ⌈log2 n⌉ + 1 | **修正**：2021 年发布；是 Experimental 且 Obsoletes 6962；**不应声称 RFC 内含 inclusion proof 的具体长度上界**（该上界不是 RFC 正文内容） | D8 |
| [33] | Rae et al., “Online, Asynchronous Schema Change in F1”, SIGMOD 2013：约 1500 台服务器、5 个数据中心、约 10 周 19 次变更；不涉及 reorganization 的变更约 10–20 分钟；查询 p50 +3.5% / p99 +4.5%，写路径 p50 +67.3% / p90 +23.9% / p99 +11.5% | **修正**：Ian Rae 所属机构为 UW-Madison（非 Google）；不要把 F1 Query 论文与 schema change 论文混为一篇 | 支持证据、D2 |
| [34] | Bairavasundaram, Goodson, Schroeder, Arpaci-Dusseau, Arpaci-Dusseau, “An Analysis of Data Corruption in the Storage Stack”, USENIX FAST 2008：约 153 万块盘、41 个月、超过 40 万次校验和不匹配；RAID 重建期间约 8%；近线盘约 10 倍于企业盘 | **修正**：作者列表无 Pasupathy，也不是 Schindler | 支持证据、D4/D7 |
| [35] | SQLite 文档：“How To Corrupt An SQLite Database File”（WAL 缺陷 3.7.0–3.51.2，3.51.3 修复；secondary journal 3.35.0→3.37.2；`sqlite3_rsync` 3.47.0+）与 Backup API / `VACUUM INTO` 文档 | 已核实 | D4/D7/D8 |
| [36] | ZFS 文档（checksums / copies）：端到端校验和；元数据默认 3 份、数据 1 份 | 已核实 | D4/D7 |
| [37] | PostgreSQL 文档（disk full / WAL）：数据盘满时写入报错；WAL 盘满可能导致 PANIC/关机；二者不能共用同一份可牺牲空间 | 已核实 | D6 |
| [38] | Kubernetes 文档（node-pressure eviction）：nodefs 可用 <10%、imagefs 可用 <15%、inode 可用 <5% 触发驱逐；默认 grace 0s | 已核实 | D6/D7 |
| [39] | RocksDB Wiki（write stalls）：slowdown 约 1ms/次；stop 可无限期；`no_slowdown` 返回 `Status::Incomplete` | 已核实 | D6 |
| [40] | GitLab 2017-01-31 postmortem：约 300GB 数据被删、约 18 小时停机；四种恢复手段中只有一种可用；备份静默失败而非成功；可用快照约 6 小时前；约 5000 projects、5000 comments、700 账户；丢失窗口约 17:20–23:30 UTC | **修正**：是四种恢复手段（不是五种）；备份是静默失败；使用 17:20–23:30 UTC 的丢失窗口 | D4/D6 |
| [41] | Dan Luu, “Files are hard”, 2015-12-13：rename 前后需要 fsync 文件与父目录；崩溃后的 rename 可能留下旧文件或空文件 | **修正**：日期为 2015-12-13；原文对「rename 崩溃后到底 old 还是 empty」的强断言并无支持，不能当作确定行为 | D7/D8 |
| [42] | fsyncgate（LWN “PostgreSQL's fsync() surprise” 及 PostgreSQL 社区记录）：fsync 失败被长期错误处理；PostgreSQL 12 起 fsync 失败直接 PANIC | 已核实 | D7/D8 |
| [43] | ext4 文档（delayed allocation）：崩溃后可能留下 0 字节文件；依赖 fsync 保证数据落盘 | 已核实 | D7/D8 |
| [44] | Danilo Sato, “Parallel Change”, martinfowler.com, 2014-05-13：expand → migrate → contract | **修正**：作者是 Danilo Sato（不是 Martin Fowler）；日期 2014-05-13 | D2 |
| [45] | Garcia-Molina & Salem, “Sagas”, SIGMOD 1987：子事务补偿；没有自动回滚；没有隔离 | 已核实 | 反面证据、D2 |
| [46] | microservices.io（Chris Richardson）Transactional outbox 模式：无共享事务、2PC 不是选项、relay 至少一次、消费者需幂等、开发者可能忘记发布 | 已核实 | D2/D3 |
| [47] | microservices.io（Chris Richardson）Saga 模式：补偿动作；无自动回滚；无隔离（隔离性为本文的解读性表述） | **修正**：隔离性表述是解释性的，原文重点是补偿与缺少自动回滚 | 反面证据、D2 |
| [48] | NIST SP 800-88 Rev.1 §2.6.3：crypto-erase 的前提是数据在写入时已按对象加密且密钥可销毁 | 已核实 | D5 |
| [49] | GDPR Art. 17（Right to erasure）：删除权、副本、例外 | 已核实 | D5/D10 |
| [50] | Candea & Fox, “Crash-Only Software”, HotOS 2003：停止 = 崩溃、启动 = 恢复；不依赖优雅关闭 | 已核实（仅机制；不引用具体重启次数，因上下文不足） | D2/D8 |
| [51] | “The Complexity Trap”（arXiv:2508.21433）：masking 约把成本减半，但为有损上下文处理 | 已核实 | 反面证据、D5 |
| [52] | Bazel Skyframe 文档：反向传递失效、变更剪枝可复活、全有或全无重建 | 已核实 | D7（派生重建） |

### 附录 A：未核实 / 无外部先例（不得作为决策依据）

| # | 内容 | 状态 | 说明 |
|---|---|---|---|
| [U1] | 「跨存储 legal hold 仲裁」的公开实现 | 未核实 | 未找到多存储统一 hold 仲裁的公开先例；本模块的 `meta/retention.jsonl` 是自创机制，需实践检验 |
| [U2] | 本地单用户产品的存储配额分配先例 | 未核实 | Kubernetes/DBOS 的配额是服务端多租户场景，不能直接证明单机产品的阈值合理 |
| [U3] | schema registry 的审批组织模型 | 未核实 | Confluent 文档描述兼容模式，不描述「谁批准变更」的组织流程；本模块的 owner+storage 双 reviewer 是自创 |
| [U4] | ChatGPT Work / Grok / dot 的数据生命周期行为 | 未核实 | 只能从界面观察，未取得官方文档；不作为设计依据 |
| [U5] | 保留期默认值（90 天 / 365 天 / 10 年）的法规依据 | 未核实 | 本模块的默认值是工程策略，不是法律意见；需要产品/法务确认 |
| [U6] | `StorageEpoch` 兼容集在单机产品中的先例 | 未核实 | 没有找到直接对照；Confluent/CRD 是服务端模型；本模块的组合收敛方式是自创 |
| [U7] | 「restore drill 每周一次」的行业频率 | 未核实 | 未找到可引用的行业标准；7 天是工程折中，可按用户配置调整 |
