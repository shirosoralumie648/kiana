# 10 执行调度、触发与资源仲裁（Work Scheduler）

> 一句话结论：**Work Scheduler 是 Kiana 执行面的“准入 + 触发账本 + 租约发放者”。它不决定做什么，只决定现在能不能跑、先跑谁、占用哪些资源、以什么身份跑；Work 头仍是 Work/Run 生命周期的唯一权威，调度器只拥有触发器、occurrence、launch intent 与资源租约这些“调度面事实”，两者用 `occurrence_id`、`launch_id`、`owner_epoch` 对账。**
>
> 状态：设计裁决，2026-11-27。本文所有取舍已拍板；不再保留“等用户决定”项。输入为模块定义、调研 findings 与引用核查 checks；核查为 `wrong` 的条目只用修正后的内容，`unverifiable` 只进附录，不作为决策依据。

## 职责与边界

### 负责

| 子域 | 具体职责 | 主要产物 |
|---|---|---|
| 多 Work 准入 | 判断一个 Work/lane 能否开始或继续；全局、租户、Work、池四级上限；配额拒绝与资源不足排队分开 | `AdmissionDecision`、`LaunchGrant` |
| 排队、优先级、公平 | 固定优先级带；带内按实测消耗加权公平；老化防饿死；交互/后台可借还 | `QueueTicket`、公平账本、`SchedulerDecisionRecord` |
| 资源池与并发 | executor / sandbox / browser / model 并发 / 写锁 / 内存与磁盘硬门槛；每 Work 与每池上限 | `PoolCapacity`、`ResourceLease` |
| 抢占、暂停、背压 | 只在安全点暂停/抢占；暂停幂等；恢复重新准入并校验事实版本；有界队列与显式降级/拒绝 | `PauseAck`、`ResumeDecision`、`DegradeAction` |
| 持久触发 | 时间/周期/事件/手动触发的持久 job；occurrence 账本；lease、missed、catch-up、exactly-once 边界 | `TriggerSpec`、`Occurrence`、`LaunchIntent` |
| 事件接入 | 去重、去抖、冷却、合并、限流、风暴熔断；同源顺序；接受与启动分离 | `EventIngressAck`、`SuppressionReason` |
| 启动对象语义 | 一次触发是“追加 Run / 新建 Work / 只刷事实”三选一；默认追加 Run | `TriggerAction` |
| 单写入口协调 | 调度器单实例；`scheduler_epoch`；launch grant 携带 `owner_epoch` 与 fence；与 Work 账本 lease 对齐 | `LaunchGrant`、`TickerLease` |
| 决策解释 | 记录输入、容量快照、选择与原因；`explain` 查询；SLO 指标 | 决策日志、指标、trace |

### 不负责

| 事项 | 归属模块 | 调度器的边界 |
|---|---|---|
| Work 内如何拆任务、什么时候开 Sub-PM | 05 pm-orchestrator、06 plan-task-graph | 只接收 `TeamDecision` 并返回准入结果；不替 PM 分解 |
| 定时任务的提示词、契约、验收标准 | PM / 契约模块 | 只保存触发定义与 occurrence 元数据，不生成任务内容 |
| 预算记账、成本归集 | budget-governor | 只使用预算预留/实际值做准入与公平；不记总账 |
| 通知、打扰用户 | human-attention | 只发布“错过了/被拒了/需要人”的事件；不投递 |
| Work 状态、Run 状态、acceptance | 02 work-ledger | 不写 `state`、`active_run_id`、acceptance；只发 launch grant 与 pause 控制 |
| Worker 执行循环、工具调用 | 08 worker-runtime | 不执行工具；只在 step 边界发暂停/取消 |
| 事实是否仍然有效 | context-builder / fact store | 恢复时读取事实版本并做准入判断，不自行改写事实 |

### 核心不变量

- **S1 唯一调度权威**：每个 `KIANA_HOME` 同时只有一个活跃 ticker；所有 Work/lane 的启动都必须经过同一个 `admit`，后台任务、cron、手动 run、恢复重派都不例外。
- **S2 Work 头唯一权威**：Work/Run 生命周期只由 Work 账本决定；调度器不得成为第二个 Work 状态机。调度面状态与生命周期冲突时，以账本为准，调度器进入 `NeedsManualReconciliation`。
- **S3 每 lane 至多一个活动执行**：一个 `(work_uid, lane_id)` 同时最多一个非终态 Run；顶层 Run 仍每 Work 唯一；并行 Worker 是同一 Work 下的子 Run（lane），不是多个顶层 Run。
- **S4 无 grant 不启动**：所有派发携带 `LaunchGrant { scheduler_epoch, owner_epoch, fence, lease_expires_at_ms, idempotency_key }`；账本拒绝过期 owner 或重复 `launch_id`。
- **S5 安全点暂停**：暂停/抢占只发生在模型响应已持久化之后、下一个工具批次之前；绝不在有副作用的工具执行中途暂停。
- **S6 有界与显式**：队列有界；每个拒绝都有类型化原因；任何抑制都有 `SuppressionReason`；不静默丢弃。
- **S7 先记账再接受**：触发器与事件先持久化 occurrence/ingress，再返回 accepted；accepted 不等于 started。
- **S8 启动至多一次、收敛至少一次**：一个 occurrence 不会被启动两次；终态通过 run ledger 与 launch intent 对账收敛；无法判定时为 `Unknown`，不自动重放。
- **S9 优先级不由被调度者定义**：带由调度器按来源与可观测信号确定；PM 自报只能在带内微调；用户才能设 pinned/deadline。
- **S10 故障域隔离**：每个 Work 独立工作区、沙箱、凭据与资源组；OOM/死循环只杀本 Work 的进程组，不连带其他 Work。

### 为什么调度器不是“另一个 Work 状态机”

Work 账本已经是每个父会话的持久文档，`owner_conversation_id` 是唯一写者，`active_run_id` 表示当前非终态 Run。调度器如果保存一份 `queued/running/paused`，就会与账本形成双写。本文的切法是：

1. **Work 账本**保存“这件事现在是什么状态、哪个 Run 是当前 Run、谁验收”。
2. **调度器账本**保存“哪个触发器在什么时候产生了一次 occurrence、这次 occurrence 是否已经被派发、哪个 executor 持有租约、排队与容量如何”。
3. 两者用 `occurrence_id + launch_id + run_id + owner_epoch` 关联；调度器不直接改 Work 生命周期，只通过 `begin_run`、`set_run_control`、`report_terminal` 三个账本入口表达意图。

这样，即使调度器文档丢失，Work 账本仍能说明“已经发生了什么”；即使 Work 会话断开，调度器仍知道“欠了哪次触发”。恢复时以两边交集对账。

## 用户原始想法与扩展

### 用户明确提出的（原文线索见 [60][61]）

| 想法 | 来源 | 本模块如何承接 |
|---|---|---|
| 用户体感始终是同一个助手，系统围绕多个可持续 Work 组织执行 | 总览 §1、§3；对话 11-08 | 多 Work 并存、切换不互相阻塞；每个 Work 有独立 lane 与资源账；调度不要求“当前对话”存在 |
| A → B → A：A 在后台继续，切到 B 不混上下文，切回 A 接着进度，晚到结果归 A | 对话 2423、2565 | Run 绑定 `work_uid/lane`；完成事件按 work_uid 归账；旧 Run 晚到只作历史，不覆盖当前；不按“最后到达”排队 |
| Work Agent 像 PM，只思考指挥，自行动态决定 Worker 数；复杂项目可有一层 Sub-PM | 总览 §1；对话 11-25 | `admit` 是硬门；PM 提交 `TeamDecision` 后拿到 `max_parallel_effective`；默认单 Worker，并行需显式获批 |
| 用户可暂停、改目标、接管；只有需要拍板才被打断 | 总览 §4；对话 2562 | `pause/resume/cancel/takeover` 状态机；用户暂停优先于任何后台策略；审批等待不占执行槽 |
| 比较所有 Agent 的总耗时与总成本，不只看 PM 窗口 | 对话 2565 | 对外指标用 accepted-outcome latency、总 token、总 slot-time；调度公平账本按实测消耗而非自报 |
| 验收独立、绑定版本；提交不等于验收 | 总览 §4 | executor 槽在 Run 终态释放，但 Work 活跃额度保留到独立验收；PM 说 done 不释放 Work 配额 |
| 复杂任务要更快更好，较弱模型也应受益 | 总览 §2 | 调度不承诺“多 Agent 一定更快”；先保证单 Worker 闭环，再按评测开启并行 |

### 由用户目标推导、但用户没有逐条指定的

| 扩展 | 为什么必须有 | 标记 |
|---|---|---|
| 多 Work 准入与租户配额 | “多个任务反复切换”必然遇到同时想跑 | 推导 |
| 触发器、occurrence、missed/catch-up | “后台/定时继续工作”必须有持久触发与错过语义 | 推导 |
| 停顿后恢复要校验“已经生效了什么” | 用户明确说恢复要可见、要能接管；不能盲目续跑 | 推导 |
| 总成本要能归到 Work | 用户要比较所有 Agent 的总成本 | 推导 |

### 调研新增、用户没有提过的

- 固定优先级带、调度量子、带内加权公平、dominant share、老化防饿死。
- executor/sandbox/browser/model 多维资源池与四级限额。
- 有界队列、类型化拒绝、降级阶梯、粗粒度 ETA。
- 安全点抢占、暂停幂等、恢复时事实版本重校验、锁的优先级继承。
- occurrence/launch intent 账本、系统分配序号、幂等键、`Unknown` 人工对账。
- 每触发器重叠策略、catch-up 窗口、100 次 missed 上限、jitter、时区与 DST 处理。
- 事件去重/去抖/冷却/合并/限流/熔断，以及“接受不等于启动”。
- 调度决策解释、审计与 SLO。

这些是模块 `origin=new` 的设计扩展，不是用户原话；文中用“调研新增”标注。相反，以下**不是**用户要求，也不在本文目标内：形式化实时 SLA、跨机房多租户、端到端严格 exactly-once、Gittins 最优调度、无限递归 Sub-PM。

## 业界与开源怎么做

| 项目/机制 | 关键做法 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Temporal Schedule [15] | 持久 Schedule 对象；`Skip/BufferOne/BufferAll/CancelOther/TerminateOther/AllowAll` 六种重叠策略；catch-up window；pause-on-failure；paused 仍占 schedule 配额 | occurrence 持久化、每触发器重叠策略、暂停状态可见 | workflow 级 durable execution 太重；默认 catch-up 一年不适合个人助手 |
| K8s CronJob [16] | `Allow/Forbid/Replace`；`startingDeadlineSeconds`；错过超过 100 次只保留最近一次并告警；并发策略只作用于同一 CronJob | 有界补跑、错过是事实、deadline 锚点 | 没有跨 Work 公平；不解决资源池 |
| GitHub Actions concurrency [17][46] | 同一 concurrency group 默认 1 running + 1 pending；`queue: max` 最多 100；FIFO；schedule 可能延迟或丢弃；最小 5 分钟；UTC | 有界 pending、诚实承认 schedule 有损 | 严格 FIFO 会让长短任务互相卡；没有 Work 级公平 |
| ChatGPT/Codex 定时任务 [18] | 活跃任务上限 3/5/10/15 随套餐；事件触发 30 次/小时、720 次/天；时间与事件不能同一任务混用；相邻事件可合并 | 产品级配额、事件/时间互斥、合并窗口 | 公开文档没有 missed/dedupe 细节，不能作为实现依据 |
| Devin Automations [19] | 多个触发 OR；可选队列，满时丢弃；50 次/小时、Slack 150 次/小时 | 触发器按 OR 组合、队列可选 | 丢弃策略对“必须完成的 Work”太粗暴；缺少补跑说明 |
| xAI Grok routines [20] | 最小 5 分钟；每 Bot 50 个 routine；300 次/小时、单 routine 200 次/小时；webhook 200 仅表示 accepted | 最小间隔、接受/启动分离、速率上限 | 没有公开的 lease、重试、catch-up 语义 |
| hermes-agent [5][6][7][8] | 先推进下一次再执行；pending slot CAS；tick 锁；崩溃 owner 记 Unknown 不重派；missed 只补一次；手动 fire 不消耗周期预算；progress 静默超时重启 | occurrence 状态机、先记账后派发、手动与周期分离、unknown 语义 | Python 线程/单 home 锁；没有多 Work 公平与资源池 |
| deer-flow [9][10][11] | `FOR UPDATE SKIP LOCKED` claim due tasks；enabled + lease 过期才可 claim；部分唯一索引保证同一任务最多一个 active run；每 owner 20 个活跃任务；连续 3 次未达预期自动暂停 | lease + 部分唯一约束 + 配额 + 自动暂停 | SQLite/Postgres 事务假设；Kiana 的 JSONL 账本需要自建 CAS |
| cline [12][13] | `BEGIN IMMEDIATE` 内做多级容量检查；90 秒 claim lease；token fence；积压只执行最新一次；事件 ingress 去重/去抖 | 多级容量、事件 ingress、fencing | SQL 存储；没有 Work 级公平 |
| DBOS queue [14] | 全局/队列/worker/优先级多层并发；滚动限流；幂等去重；`skip locked` | 四层限额、限流、去重 | 通用 workflow 引擎，接入成本高 |
| Borg [21] | 优先级带；quota 在准入时直接拒绝；production 带内禁止抢占以免级联；非压缩资源（内存/端口）是硬约束 | 带、quota 与资源不足分开、非压缩资源硬门槛 | 数据中心规模；只对 production 带禁止带内抢占，不能照搬为所有带 |
| DRF [22] | 多资源 max-min 公平；dominant share； truthful demand 下策略防真 | 多资源公平的度量方式 | 实验显示 DRF 对大任务更有利（65s vs CPU-fair 173s），小任务并不吃亏；它不保护交互延迟 |
| Sparrow [23] | 调度器批量采样 executor；late binding；每 priority/user 队列；中位响应仅比理想高 12%，late binding 平均 14%、最高 45% | 本地 executor 选择、减少队头阻塞 | 任务毫秒级、同质；Agent 任务分钟到小时，不能照搬采样频率 |
| Tiresias [24] | 2DAS 按空间（GPU 数）与时间（已服务时间）排序；优先级在固定间隔重算并冻结；等待只用于防饿死提升 | 量化重算、冻结、防饿死 | GPU 训练作业；维度定义与 Agent 不同 |
| Ray [25] | 两级调度：全局调度器 + 每节点本地调度器；本地优先降低延迟；GCS 存对象元数据 | 全局决定 Work、本地决定 executor；两级所有权 | 分布式对象存储与 actor 模型，Kiana 首版单机 |
| Autellix [28] | 以“程序/agent”而非单请求为调度单位；MLFQ；等待/服务比超阈值提升到 Q1；在 step 边界做抢占与批处理 | Work 级公平、step 边界抢占、防饿死 | GPU KV cache 与连续批处理；收益随负载变化，不能直接外推 |
| Justitia [29] | agent 级虚拟时间；按完成顺序而非到达顺序公平；MLP 预测服务成本；非抢占 | 以 Work 为公平单位、成本预测作为提示而非真值 | 预测误差 26% 最坏情况；Kiana 不能用预测替代实测 |
| AIOS [30] | 默认 RR；最多 250 并发 agent；context snapshot；kernel 级调度 | 多 agent 并发上限、快照 | 研究原型；没有 Work 生命周期 |
| Kairos [31] | 0.5 秒调度槽；内存感知派发；优先级预测 + 内存门控 | 短调度量子、内存硬门槛、派发前检查 | GPU 推理场景；0.5 秒是推理槽，不是 Agent step |
| SEDA [34] | stage + 有界队列 + 显式 load shedding；过载时主动拒绝 | 有界队列、类型化拒绝、分层降级 | 线程池/网络服务；Agent 任务不可简单丢弃 |
| Chubby / Kleppmann [35][49] | lease + sequencer/fencing token；旧持有者的写必须被存储拒绝 | `scheduler_epoch`/`owner_epoch`/fence | 需要存储层配合；仅靠内存判断无效 |
| MillWheel / Beldi [26][27] | 系统分配 ID + 幂等去重 + intent 重放；at-most-once 原子日志 + at-least-once 重放；sequencer 使旧 worker 失效 | occurrence/launch intent、幂等键、旧 executor 失效 | 流处理/无服务器；Kiana 是本地 JSON 文档 |
| Airflow / anacron [47][48] | Airflow 每个未跑 slot 都补；anacron 只补一次并记录 missed | 按触发器选择 catch-up 语义 | 二者都不是交互式 Agent 调度器 |
| TRACE / AgentRewind [45][32] | 恢复前检查是否仍满足准入；上下文与环境一起 checkpoint；rewind memory 记录被否定的假设 | resume 重新准入、上下文+工作区快照、失败假设复用 | 研究原型；checkpoint 成本与存储未给出 |
| Firecracker / K8s memory [33][42] | microVM 强隔离；cgroup 内存限制；OOMKilled 137 | 每 Work 资源边界、OOM 只杀本组 | 首版不必上 microVM；非 Linux 平台 fallback 较弱 |

归纳出六条共性：

1. **成熟实现都先持久化“触发/occurrence”，再派发执行**；区别只在存储与状态机细节。
2. **资源仲裁一定是多层的**（全局/租户/队列/Work/池），单一信号量必然在某个维度失控。
3. **重叠与错过是产品语义，不是实现细节**；默认必须保守，且要让用户看见 missed。
4. **exactly-once 靠幂等键、去重和 unknown 对账，不靠无限重试**；端到端严格 exactly-once 不存在。
5. **单写者靠 lease + fencing，而不是靠“我觉得旧进程已经死了”**。
6. **公平与优先级要分离**；优先级不能由被调度者自报，否则所有 Work 都会声称自己紧急。

## 研究证据

### 支持本设计的证据

- **调度单位应是 Work/程序，而不是单次模型请求**：Autellix 以 agent 程序为单位做 MLFQ，在 step 边界切换，18x fewer swaps [28]；Justitia 以 agent 为公平单位，按完成顺序计费 [29]。这支持 S3 与 D1/D15。
- **两级调度可行**：Ray 的全局 + 本地两级调度在 60 节点上达到 >1M tasks/s，100 节点 1.8M tasks/s，100M 任务 54 秒 [25]。这支持 D1 的“全局决定 Work、本地选 executor”。
- **优先级带 + 冻结重算**：Borg 用优先级带并在带内做抢占/配额 [21]；Tiresias 的 2DAS 在固定间隔重算并冻结优先级 [24]；EEVDF 用 lag 资格、virtual deadline、latency-nice 四个正交维度避免单一标量优先级 [37]。这支持 D2/D3。
- **有界队列与显式拒绝**：SEDA 在 1024 客户端下 201 Mbps，而朴素线程模型 173 Mbps；最大响应时间 3.9s vs 93.7s/37.4s；在 5 秒阈值下 98% 请求被拒绝而不是排队崩溃 [34]。Google SRE 建议在拒绝层之上重试、每客户端重试预算 <10%、按资源而非 QPS 估算容量 [40]。这支持 D6。
- **occurrence/launch 账本有效**：hermes 的 pending slot + fire claim 保证同一周期一次执行，崩溃 owner 记 Unknown 而不重派 [5]；deer-flow 的 `SKIP LOCKED` + 部分唯一索引保证同一任务最多一个 active run [9]；cline 的 90 秒 lease + token fence 防重复执行 [12]。这支持 D11/D14。
- **实测消耗公平优于自报**：VTC 以 token 时间计费，在工作守恒下把服务差控制在 2x 以内 [39]；DRF 用 dominant share 处理多资源 [22]。这支持 D4。
- **隔离需要硬边界**：Firecracker 启动 <125ms、内存 <5MB、150 台/秒 [33]；K8s 无内存 limit 时容器可能被节点 OOM killer 杀死，有 limit 时 OOMKilled 退出码 137 [42]。这支持 D8。
- **恢复需要环境 + 上下文一起校验**：AgentRewind 同时 checkpoint 上下文与工作区，去掉环境回滚后成功率降到 43.9%，去掉上下文回滚降到 65.9% [32]；TRACE 在恢复时重新检查准入条件，成功率 92.6%–98.3% [45]。这支持 D7。
- **默认单 Worker 有依据**：Anthropic 多 Agent 研究显示多 Agent 比单 Agent 高 90.2%，但 token 消耗约 15x，且 80% 的差异可由 token 使用解释；编码任务上并行反而更少 [51]。260 个配置的研究显示多 Agent 收益从 +80.8% 到 -70.0% 不等，取决于任务结构 [52]。这支持 D15 的保守默认。
- **PM 自报不可靠**：校准研究发现 verbalized confidence 只能把 ECE 相对降低约 50%，仍然校准很差 [38]；MAST 从 150 条专家标注轨迹归纳出 14 种失败模式，其中“自报完成/验证缺失”是重要一类 [53]。这支持 D2/D16。

### 反面证据与限制

- **端到端 exactly-once 不可能**：分布式系统只能做到 at-least-once + 幂等/去重，或 at-most-once [50]；MillWheel 的 dedup 只能在发送方停止重试后 GC [26]；Beldi 把 exactly-once 拆成“原子日志的 at-most-once + intent 重放的 at-least-once” [27]。因此本文只承诺 launch at-most-once + settle 收敛，不承诺端到端 exactly-once。
- **调度器本身会成为新的过载点**：metastable failure 研究记录 22 起事故、来自 11 个组织，AWS 内部 4 起/15 个组织 [41]。重试、队列、健康检查都可能形成反馈环；必须有重试预算、熔断与队列上限。
- **GitHub Actions 的 schedule 是有损的**：高负载时可能延迟，甚至丢弃；最小间隔 5 分钟；默认 UTC [17][46]。不能把“定时”当保证。
- **多 Agent 不是免费加速**：Anthropic 的 15x token、Scaling Agent Systems 的 -70% 极端值、MAST 的失败模式都说明并行需要准入门与验收门 [51][52][53]。
- **LLM-as-judge 不是可靠验收**：GPT-4 与人类一致率约 80%，且存在位置、冗长、自我增强偏差 [54]。调度器不能因为“judge 说完成”就释放 Work 配额。
- **token 不是唯一成本**：35k 次运行的研究显示，三分之一 token 的配置反而慢 20%–80% [55]。因此指标必须同时看 accepted-outcome latency，而不是只省 token。
- **DRF 的修正事实**：原 finding 说 DRF 牺牲小任务，核查为 wrong。修正后：大任务 DRF 65s vs CPU-fair 173s；小任务 DRF 25s，3/4/5/6 slot 分别为 61/39/35/56s；35/91 是完成数。DRF 并不惩罚小任务，但它也不提供交互延迟保护 [22]。这反而支持“公平归公平、交互带归交互带”。
- **Sparrow 的修正事实**：12% 是响应时间高于理想，不是吞吐；late binding 最高 45%、平均 14%；采样在调度器侧、每 priority/user 一个队列 [23]。不能把它解释成“随机派发一定更好”。
- **Borg 的修正事实**：只有 production 带禁止带内抢占；其他带可细粒度抢占；quota 在准入时直接拒绝而不是排队 [21]。本文选择“统一跨带抢占、带内不抢占”，是更保守的简化，不是 Borg 原样。
- **K8s CronJob 的修正事实**：错过的 100 次不是硬停，而是只保留最近一次并告警；`startingDeadlineSeconds` 从期望创建时间算，不是从上次完成算 [16]。本文的 missed 上限与 deadline 锚点按此实现。
- **SEDA 的 98% 拒绝率不是目标**：它说明过载时必须快速失败，而不是说明应频繁拒绝。个人助手应优先降级与排队，拒绝是最后手段。
- **优先级反转真实存在**：Mars Pathfinder 的优先级继承事故说明共享资源会让高优先级任务被低优先级持有者卡住 [36]。浏览器槽、写锁、审批代理都可能是这类资源。
- **K8s 内存文档没有“会影响其他容器”的原文**：核查为 wrong，本文只使用“无 limit 可能被节点 OOM killer 杀死；有 limit 时 OOMKilled 137”这一可核实表述 [42]。

## 设计决策

### D1. 三层职责与两级调度：全局 Scheduler 决定“哪个 Work”，PM 决定“Work 内哪个任务”，Runtime 只执行

**决策**

- 进程级 `WorkScheduler` 是唯一准入者，拥有容量、队列、触发器、occurrence、租约与公平账本。
- PM 拥有 Work 内分解与 `TeamDecision`，向调度器提交 `AdmissionRequest`，不得自行派发 Worker。
- `WorkerRuntime` 只接受 `LaunchGrant` 启动；本地 executor 选择由 runtime/scheduler 的 executor 采样决定。
- 调度单位是 `(work_uid, lane_id)`；Run 是执行尝试；Worker 是子 Run。

**理由**

Work 级公平需要跨 Work 的全局视野，而任务分解只有 PM 知道；把两者混在一起会导致要么 PM 争抢资源，要么全局调度器过度了解局部 DAG。Ray 的两级调度证明“全局粗粒度 + 本地细粒度”可行 [25]；Borg 也把机器级调度与任务级优先级分开 [21]。Kiana 现有 `WorkHeader` 已有 `active_run_id` 与 owner 语义 [1]，适合作为 Work 级调度单位。

**依据**

[1][21][25][5][30][28]

**反面证据与应对**

- 两级调度可能在全局看不到本地空闲时低载：用 `CapacityReport` 周期上报与“本地 executor 采样 + late binding”缓解 [23]。
- PM 可能过度请求：`AdmissionDecision` 返回 `max_parallel_effective`，PM 必须按有效值执行；超发请求直接拒绝。
- 全局调度器成为单点：见 D14 的 ticker lease 与启动对账。

**被否决的备选**

- 每个 Run 一个全局队列：无法做 Work 级公平，长任务会被短任务反复插队。
- PM 自己调度、全局只做观察：无法阻止多个 Work 同时打满机器，也无法做配额。
- 每个会话一个调度器：多会话会同时派发，等于没有全局仲裁。

### D2. 优先级用固定带 + 带内微调，PM 自报不能跨带；用户显式 pin/deadline 才进入高带

**决策**

| 带 | 谁可以设置 | 判定信号 | 抢占关系 |
|---|---|---|---|
| `Interactive` | 调度器 | 用户当前前台回合正在等待结果 | 可抢占所有低带；不可被任何带抢占 |
| `UserPinned` | 用户 | 用户显式 pin，最多 3 个 Work | 可抢占 `Normal/Scheduled/BestEffort` |
| `Normal` | 默认 | 普通 Work、PM 发起的子任务 | 可抢占 `Scheduled/BestEffort` |
| `Scheduled` | 调度器 | 时间/事件触发的后台 Work | 可抢占 `BestEffort` |
| `BestEffort` | 调度器 | 索引、清理、预取、维护 | 最先被抢占 |

- 用户可给 Work 设 `deadline_ms`；当 deadline 进入 `deadline_window` 时最多提升一个带，但不能提升到 `Interactive`。
- PM 的 `PmUrgency` 只用于同带内排序，最多 +1 个子级，且必须记录理由；不得跨带，不得改 deadline。
- 审批等待不是带：`AwaitingApproval` 不占 executor 槽；批准后原带 + `ApprovalResume` 提升，保证同一 Run 不因等待审批被后台任务挤掉。
- 所有带外提升都写入 `SchedulerDecisionRecord`，可按 Work 审计。

**理由**

如果让 PM 自报“我很急”，所有 PM 都会学会报最高优先级；校准研究也表明模型自报置信度很不可靠 [38]。固定带把“谁有资格定义紧急”从被调度者手里拿走；带内再按实测消耗做公平。EEVDF 的 lag/virtual deadline 说明单一优先级不够，但它的四个维度可以由调度器计算，不需要 PM 自报 [37]。Borg 的带做法在工业界已验证 [21]。

**依据**

[21][37][38][23][53]

**反面证据与应对**

- 用户 pin 太多会让高带失去意义：硬上限 3 个 `UserPinned`，超出需先取消一个；`Interactive` 不允许 pin，只由前台回合产生。
- deadline 悬崖会造成最后一刻拥塞：deadline 提升窗口至少覆盖一个典型 step，且提升只影响排序，不改变配额；到期仍未完成的 Work 记 `DeadlineMissed`，不无限插队。
- 低带可能饿死：D4 的保留份额 + 老化 + 最长等待上限兜底。

**被否决的备选**

- PM 自报 0–100 的标量优先级：无法防博弈，也无法解释。
- 纯 EDF（最早 deadline 优先）：没有 deadline 的后台任务会被无限推迟；且 deadline 可能被伪造。
- 全 FIFO：交互请求会被长任务卡住，用户体感直接崩坏。
- 实时 `SCHED_FIFO` 式硬优先级：Agent 任务不可预测，饥饿代价太高。

### D3. 500ms 调度量子 + 单一最早到期 timer；优先级在量子内冻结，只在 step 边界重算

**决策**

- ticker 默认 500ms；每次 tick 重算一次就绪集合与优先级，量子内冻结。
- 只维护一个“最早到期”的 timer（`kiana-durable` 的 timer host），不为每个 Work 建独立 timer。
- 长时间等待分段；timer 回调必须重新读取持久状态并用 CAS 判断是否仍需动作，不能依赖 disarm 成功。
- 交互请求可以 `Notify` 唤醒 ticker，但仍走同一准入，不绕过容量。
- 抢占检查只在模型 step 边界与工具批次之间，且每个量子最多一次。
- 目标：`admit` p95 决策延迟 < 100ms；tick 本身的 CPU 开销 < 1%。

**理由**

Tiresias 的优先级在固定间隔重算并冻结 [24]；Kairos 的调度槽是 0.5 秒 [31]；Autellix 在 step 边界而非 token 边界切换 [28]。Kiana 主程序在单线程 `LocalSet` 上，rquickjs 与部分会话状态 `!Send`；频繁全局重排会直接卡住会话。现有 timer 的 disarm 是 `FnOnce` 且 drop 不取消，回调可能已经越过 disarm 标志 [3]；因此必须“回调重读状态 + CAS”，不能假设取消生效。

**依据**

[3][24][28][31][37][4]

**反面证据与应对**

- 500ms 对“用户刚敲回车就要看到反应”可能太慢：交互请求有快速路径，在下一个 tick 立即处理；若 p95 决策 >100ms，再降到 100ms tick 或事件驱动增量重排。
- 量子内冻结会让新到的高优先级等最多一个量子：可接受；紧急用户取消/暂停走控制面，不等量子。
- 单 timer 的时钟跳变：使用单调时钟计算等待，墙钟只用于 `scheduled_for`；唤醒后重新计算。

**被否决的备选**

- 每 Work 一个 timer：数量不可控，且 timer 回调与 disarm 竞争会重复派发。
- 每 token/每工具调用重排：开销大，且在单线程下会饿死会话。
- 10ms tick：无意义地消耗 CPU，Agent 任务粒度远大于此。

### D4. 带内按实测消耗做加权公平 + 老化；自报需求只做可行性下限，不作为公平依据

**决策**

- 每个 Work 维护 `UsageVector { model_tokens_in, model_tokens_out, executor_slot_ms, browser_slot_ms, wall_ms }`，终态时由 budget-governor 的 actual 值结算。
- 带内用虚拟时间 WFQ：`cost = w_token*(in+out) + w_slot*slot_ms + w_wall*wall_ms`，`vt = max(vt, global_vt) + cost/weight`；选择 `vt` 最小的可运行 Work。
- 多资源准入用 dominant share 检查：任一资源份额超过 `burst_cap`（默认 2x 公平份额，10 分钟窗口）时暂停该 Work 的新增并行。
- 权重默认每 Work 相等；用户 pin 的 Work 在同带内权重 2；`Scheduled`/`BestEffort` 有滚动 1 小时的保底份额。
- 老化：等待超过 `aging_threshold` 的 Work 获得 `lag` 补偿；连续被跳过 `max_skips` 次后强制进入下一个空槽。
- PM 的 `demand` 只用于判断“至少需要多少资源才可行”，不参与排序；实际给多少由调度器决定。

**理由**

Agent 任务的成本差异主要来自 token 与 step 数，而不是请求数；VTC 用 token 时间计费并在工作守恒下给出 2x 服务差上界 [39]。DRF 的 dominant share 适合多资源，但其原始实验并不证明能保护交互延迟 [22]，所以交互由带保证，公平只在带内做。用自报需求排序会被 PM 博弈，且校准研究说明自报不可靠 [38]。

**依据**

[22][39][28][29][38]

**反面证据与应对**

- 权重与成本参数可能难调：首版所有权重相等，只对 pin 做 2x；用评测校准，不开放任意权重给 PM。
- WFQ 在突发短任务下可能让长任务等待：老化 + `max_skips` 强制推进。
- 预测成本可能偏离实际：只用于准入下限，结算用 actual；偏差超过 2x 时记 `EstimateMiss` 并调整估计器。

**被否决的备选**

- FIFO：长任务阻塞所有人。
- 纯轮询（RR）：不考虑成本，短任务会被长任务拖慢；AIOS 的 RR 是研究原型默认，不适合作为产品公平策略 [30]。
- 纯优先级：低带饿死。
- 按 PM 自报 token 预算分配：可被虚报，且预算不等于实际消耗。

### D5. 多维资源池 + 四级限额；配额不足直接拒绝，资源不足才排队；内存/磁盘是硬门槛

**决策**

资源维度与默认池：

| 池 | 单位 | 首版默认 | 说明 |
|---|---|---|---|
| `executor` | 槽 | 8（沿用现有后台并发上限），且受内存门控 | 每个槽是一个可运行 Agent loop 的许可 |
| `sandbox` | 槽 | 与 executor 同数，懒分配 | 每 Run 一个沙箱；只读任务可共享只读快照 |
| `browser` | 槽 | 2 | 每槽一个独立浏览器 profile；不跨 Work 共享可变状态 |
| `model` | 并发 lease | 由 provider 配置 | 与 budget-governor 的 token 预算分开：这里管并发/RPM，不记钱 |
| `write_lock` | 锁 | 每工作区 1 | 同一工作区同一时间一个写者；读多写少时用 MVCC/快照 |
| `memory` | 字节 | 硬门槛 | `available - headroom` 必须大于 `peak_estimate` |
| `disk` | 字节 | 硬门槛 | 工作区/沙箱/快照配额；低于阈值拒绝新沙箱 |

四级限额：

1. 全局：`executor`/`sandbox`/`browser`/`model` 总量；`max_active_works`。
2. 租户/用户：默认 20 个活跃 Work（参考 deer-flow 的 owner quota [10]）；`max_pinned=3`。
3. Work：默认 1 个 Worker；授权后 3 个；只读研究最多 5 个；Sub-PM 深度最多 2。
4. 池/触发器：每池并发、每触发器事件速率、每 Work 队列长度。

- **配额不足**（用户/租户活跃 Work 超限、pin 超限、模型套餐不允许）→ `Reject{QuotaExceeded}`，不排队。
- **资源不足**（executor/browser/memory 暂时不够）→ `Queue`，带 ticket 与粗 ETA。
- 内存准入必须在派发前检查；host 内存压力超过 `pressure_high` 时暂停新派发，已有 Work 继续到安全点。
- 模型并发 lease 由调度器发放，budget-governor 只校验预算；两者都用 reservation，避免“预算够但并发打爆 provider”。

**理由**

现有 Kiana 只有一个进程级 `Semaphore`（默认 8）供所有后台任务共享 [56]，无法区分浏览器、沙箱、模型并发，也无法阻止一个 Work 占满。Borg 把 quota 拒绝与资源不足分开 [21]；K8s cgroup 与 Firecracker 证明硬边界可行 [42][33]；Sparrow 的 late binding 说明 executor 选择应尽量晚、由本地容量决定 [23]。

**依据**

[10][21][23][31][33][42][56]

**反面证据与应对**

- 过度分区会让机器空闲：池之间允许借还；`Scheduled/BestEffort` 可借用空闲交互容量，交互到来时在安全点收回。
- 内存估计不准：使用 EWMA + 历史峰值上界，并保留 20% 或 512MiB 的 headroom；OOM 后把该 Work 的估计上调并隔离槽位。
- 非 Linux 平台没有 cgroup：强隔离 profile 直接拒绝启动，弱隔离 profile 明确标注“只能进程组隔离”，不假装等价。
- 沙箱启动成本高：Firecracker 启动 <125ms、150 台/秒 [33]，可以接受；首版先用进程+工作区隔离，microVM 作为 P2。

**被否决的备选**

- 一个全局 Semaphore：就是当前状态，无法做 Work 公平与资源隔离。
- 每 Work 固定分区：小 Work 浪费，大 Work 无法突发。
- 无限制并发：会直接打爆内存/model rate limit，且 OOM 会连带所有 Work。

### D6. 有界队列 + 类型化 `AdmissionDecision`；先降级、再排队、最后拒绝；ETA 只给粗桶

**决策**

```text
Admit
  → Degrade（只降不升：减少 Worker 数、降低模型档位、延后后台预取）
  → Queue（有界，带 ticket/position/ETA/expires_at）
  → Reject（类型化，带 retry_after）
```

- 默认全局队列 64 个 admission 请求；每 Work/lane 最多 1 个 pending 请求（新请求合并到旧请求）。
- 交互请求默认最多等 5 秒；等不到则 `Reject{NoCapacity}` 并把可选动作告诉用户（取消某后台 Work / 降低并行 / 稍后重试），不静默挂起。
- 普通/后台请求默认排队 15 分钟；超过 `expires_at` 或 deadline 不可达时拒绝。
- `RejectReason` 至少包含：`QuotaExceeded`、`MemoryHardLimit`、`PoolUnavailable`、`QueueFull`、`DeadlineUnreachable`、`WorkNotRunnable`、`ParallelUnsupported`、`CapabilityDenied`、`SchedulerNotLeader`。
- ETA 只给 `Immediate(<1s)`、`Short(<30s)`、`Medium(<5min)`、`Long(>5min)`、`Unknown` 五档；基于 EWMA 服务时间、前面排队的成本与当前有效槽数；不承诺精确分钟。
- 降级只在契约允许时执行；如果契约要求固定 Worker 数/固定模型档，降级跳过，直接排队或拒绝。

**理由**

SEDA 证明无界队列会在过载时把延迟推到不可用（最大 3.9s vs 93.7s）[34]；SRE 建议在拒绝层之上重试并设每客户端预算 [40]；metastable failure 说明“排队-重试-再排队”会自我强化 [41]。ETA 不可靠是 Agent 任务的现实：Autellix/Justitia 的成本预测都有显著误差 [28][29]，所以只给粗桶。

**依据**

[34][40][41][28][29][9][19]

**反面证据与应对**

- 降级可能改变验收条件：只允许不改变验收契约的降级（如减少并行、降低预取）；改变模型档位必须由 PM/契约显式允许。
- 队列满时拒绝用户请求体验差：交互请求优先抢占后台；拒绝时给出可执行选项，而不是只报错。
- ETA 误差大：标注 `Unknown` 比给假精度好；UI 不显示倒计时承诺。

**被否决的备选**

- 无界队列：最终 OOM 或全盘变慢。
- 静默丢弃最旧请求：用户不知道哪次 Work 没跑。
- 单一阈值直接拒绝（SEDA 式 98% 拒绝）：适合短请求服务，不适合个人助手。
- 给精确 ETA：会反复打脸。

### D7. 抢占/暂停只在安全点；pause 幂等；resume 重新准入并校验事实/工作区版本；批准等待不占执行槽

**决策**

安全点仅包括：

1. 模型响应已完整持久化，尚未开始下一个工具批次；
2. 工具批次开始前，且没有副作用工具在飞行中；
3. Run 终态写入后、下一个 occurrence 派发前。

不允许：

- 工具执行中途暂停（尤其写文件、发请求、提交、支付）；
- 模型流式输出中途暂停（可取消请求，但 Run 记 `Cancelled` 而非 `Paused`）；
- 审批等待期间占用 executor 槽。

暂停语义：

- `PauseRequest { pause_id, reason, requested_by, ttl_ms }`；同一 `pause_id` 重复请求返回 `Existing`，不重复 checkpoint。
- 多来源暂停合并，取最强 reason；用户暂停 > 审批等待 > 抢占 > 配额。
- `Paused` 释放 executor/model/browser 槽，保留 Work owner lease（心跳续租）与工作区磁盘租约；不占执行槽但计入活跃 Work 配额与 `max_paused_works`。
- 用户暂停默认不自动恢复；TTL 到期后进入 `NeedsManualReconciliation` 或按配置自动恢复。审批等待不设 TTL，但 owner 死亡时审批失效。

恢复语义：

- `resume` 先重新走 `admit`，拿到新 grant 后才允许继续；不能因为“之前有槽”就直接恢复。
- 校验 `checkpoint_id`、`contract_hash`、`fact_revision`、`workspace_revision`、`owner_epoch`。
- 事实版本变化且影响未执行决策 → `ResumeInvalidated`，交回 PM 重规划，不静默续跑（TRACE 的 re-eligibility [45]）。
- 工作区版本不匹配 → 优先恢复到 checkpoint 的工作区快照；快照不可用则要求 PM 重新规划（AgentRewind 的环境回滚 [32]）。
- owner epoch 过期 → 重新 claim owner，旧审批作废，重新走审批（fail-closed，与 02 的审批绑定规则一致）。

抢占策略：

- 只允许跨带向下抢占；同带内不抢占（比 Borg 更保守，Borg 只在 production 带禁止带内抢占 [21]）。
- 先等自然边界：`preempt_grace_ms` 默认 10 秒；交互请求超过 grace 才在下一个安全点抢占。
- `Replace` 重叠策略只对 `Refresh` 类 Work 生效，且必须先 checkpoint；旧 Run 的产物保留为历史。
- 共享锁的优先级继承：高带 Work 等待低带 Work 持有的写锁/浏览器槽时，持有者临时继承高带直到释放，避免 Mars Pathfinder 式反转 [36]；超过 `lock_ttl` 可强制回收。
- 抢占/恢复的浪费计入 `wasted_token`/`wasted_slot_ms`；如果恢复失效率 > 20% 或额外 token > 15%，默认关闭抢占，只保留准入预留。

**理由**

Agent 的副作用不可回滚，工具中途暂停会留下半完成状态；AgentRewind 与 TRACE 都强调上下文与环境的对齐检查 [32][45]。Llumnix 的 preemption/migration 也有成本，只有在收益大于迁移成本时才值得 [44]。审批等待本质是等人，不应占机器。

**依据**

[32][45][44][21][36][8]

**反面证据与应对**

- checkpoint 成本未知：AgentRewind 未报告存储/延迟；首版只在用户暂停与审批等待时 checkpoint，抢占默认关闭（feature flag），用评测决定是否开启。
- 恢复校验可能频繁失败：把 `fact_revision` 粒度做细，只失效相关事实；失败时返回具体差异，不要求全量重跑。
- 优先级继承可能让低带长时间占高带：继承只到锁释放，且有 TTL；不允许继承者扩大工作范围。

**被否决的备选**

- kill + 重新开始：丢失已完成工作和副作用上下文。
- 只在 Run 结束后暂停：用户等不了，且无法及时释放资源。
- 每 token 抢占：成本极高，且 LLM 请求中断会浪费已生成内容。
- 审批等待继续占槽：会阻塞其他 Work，且审批可能等几小时。

### D8. 每 Work 独立工作区/沙箱/凭据；共享缓存只读且版本绑定；OOM/死循环只杀本组

**决策**

- 每个 Work 一个工作区根（或独立 git worktree）；沙箱只挂载该根，不挂载其他 Work。
- 每个 Run 一个沙箱槽；只读研究任务可共享只读快照，但写任务必须独占沙箱。
- 凭据由 broker 按 Work 发放，短 TTL，Run 终态/暂停时撤销；不把长期 token 写进工作区。
- 共享缓存只允许：内容寻址的只读缓存、模型前缀缓存、按 `workspace_revision + 完整工具历史` 键控的工具结果缓存（TVCACHE 的结论：完整历史键控可把命中率做到 70%、加速 6.9x [43]）。禁止跨 Work 共享可变工具结果。
- 每个 Work 一个进程组 + cgroup（Linux）：`memory.max`、`cpu.max`、`pids.max`；OOM 只杀该组并记 `ResourceExhausted`。
- 连续 2 次资源失败/无进展 → 自动暂停该 Work 并通知 PM（参考 hermes 的 failure_limit=2 [8]；deer-flow 的 3 次未达预期暂停 [11]）。
- 槽位回收前隔离：清理临时目录、浏览器 profile、孤儿进程；清理失败则 drain 该槽并替换，不复用。
- 非 Linux 平台：支持进程组 + 工作区隔离；`strong_isolation` profile 不可用时拒绝启动并给出原因，不降级冒充。

**理由**

当前 Kiana 的并发 Worker 共享工作区，panic 后 Running 状态可能残留到重启，`/restore` 不检查正在运行的 Worker [61]；这是明确的现状风险。TVCACHE 说明缓存收益大，但必须把完整历史与工作区版本纳入键，否则会读到错误结果 [43]；Firecracker/K8s 提供硬隔离手段 [33][42]。Anthropic 的多 Agent 研究也指出共享文件系统会放大冲突 [51]。

**依据**

[33][42][43][8][11][51][61]

**反面证据与应对**

- 每 Work 沙箱启动成本：首版用进程 + 工作区，microVM 只在 `strong_isolation` profile 启用；Firecracker 启动 <125ms，可接受 [33]。
- 浏览器 profile 很重：browser 池默认 2，按需启动，空闲 5 分钟回收；同一 Work 复用 profile，跨 Work 不复用。
- 缓存键过大：只对读多写少的工具启用；键控完整历史可用哈希链，不存全文。

**被否决的备选**

- 所有 Worker 共享工作区：当前缺陷，会互相覆盖。
- 只靠进程隔离：无法限制内存/CPU，OOM 会连带宿主。
- 跨 Work 共享可变缓存：会把 A 的错误结果喂给 B。

### D9. 一次触发默认“追加 Run”；只有显式模板才“新建 Work”；“只更新事实”是受限的系统 Job

**决策**

触发器必须声明唯一 `TriggerAction`：

| 动作 | 语义 | 适用 | 约束 |
|---|---|---|---|
| `AppendRun`（默认） | 在既有 Work 的指定 lane 上追加一次 Run | 周期巡检、事件驱动、用户“再跑一次” | 受 D10 重叠策略与 S3 约束 |
| `CreateWork` | 用模板新建一个 Work，再在其中跑 Run | 明确的“每次创建一个新任务”，如每日独立报告 | 必须显式配置；用 occurrence key 幂等；不得成为默认 |
| `FactRefresh` | 只运行受限的只读探测 Job，更新事实存储，不产生 Run | 价格/状态/索引刷新 | 只读、无副作用、有资源上限；不得借机执行任务 |

- 触发器本身不携带任务内容；内容由 PM/契约在 Work 模板中定义。
- 一次触发只产生一个 occurrence；occurrence 只产生一个 launch；launch 只对应一个 Run（或一个系统 Job）。
- 旧 cron job 迁移：带 Work 语义的映射为 `TimeTrigger + AppendRun`；纯维护脚本映射为 `SystemJob`（`FactRefresh`/`Maintenance`），仍走同一调度器与资源账，但不创建 Work、不参与验收。
- 不允许“触发器隐式新建 Work”或“触发器同时追加 Run 又新建 Work”。

**理由**

用户要的是 A→B→A 的连续性，默认新建 Work 会让同一件事产生多个身份，上下文、验收、历史都断裂。Temporal 的 Schedule 默认也是触发 workflow，而不是每次新建 schedule [15]；hermes/deer-flow 的周期任务都绑定固定 job [5][9]。同时，确实存在“每天生成一份独立报告”这类需要新 Work 的场景，所以保留显式 `CreateWork`。FactRefresh 是用户问题里“只更新事实”的合法落点，但必须受限，否则会变成绕过 Run 验收的隐藏执行。

**依据**

[1][5][9][15][18][19]

**反面证据与应对**

- 新建 Work 在重试时可能重复：用 `(trigger_id, occurrence_seq)` 映射到固定 `work_uid`，重复创建返回已有 Work。
- FactRefresh 可能被滥用：只读能力、无工具副作用、执行预算上限、结果只进事实存储；发现需要行动时只能向 PM 发 `request_run`，不能自行启动。
- 迁移旧 cron 可能改变语义：先 shadow 运行对比 `next_run_at`/执行次数，再切换；保留旧 job id 映射。

**被否决的备选**

- 每次触发都新建 Work：破坏连续性，Work 数量爆炸。
- 触发只更新事实、不执行：无法完成“到点自动干活”。
- 一个触发器多个动作：状态机与幂等键都会变得不可判定。

### D10. 触发器类型互斥、同一 Work 多触发器 OR；重叠默认 Coalesce；手动 run 不推进周期

**决策**

- 每个触发器只能是 `Time`、`Event`、`Manual` 之一，不能把时间和事件混在同一触发器里（ChatGPT 的产品约束 [18]；Grok 的新事件只影响未来触发 [20]）。
- 同一 Work 可以配置多个触发器，它们按 OR 组合；同一时刻多个触发器命中同一 lane 时，按 lane 的活动执行与各触发器的重叠策略处理。
- 每触发器可选重叠策略：
  - `Skip`：有活动执行时直接记 `Skipped{overlap}`，不排队；适合高频巡检。
  - `Coalesce`（默认）：把待执行 occurrence 合并为一个，保留最新输入与合并的事件集合；适合大多数周期任务。
  - `Queue{max_pending}`：最多保留 N 个待执行 occurrence；只对显式幂等、每次都必须跑的任务开放。
  - `Replace`：取消当前 Run 并启动新的；只对 `Refresh` 类 Work 开放，且必须先 checkpoint、保留旧产物。
- 同一 `(work_uid, lane_id)` 串行：一个活动 Run 时，新 occurrence 不能直接启动；由重叠策略决定 skip/coalesce/queue/replace。
- 手动 `run_now`：
  - 创建 `source=Manual, extra=true` 的 occurrence，不推进周期、不消耗 `max_runs`/周期预算（hermes 的 extra fire 语义 [7]）。
  - 若 lane 空闲，按交互/用户 pin 带立即准入；若已有 Run，返回 `AlreadyRunning{run_id, can_interrupt}`，由用户显式选择“排队/打断”。
  - 手动 occurrence 仍参与幂等与审计，但不覆盖待执行的周期 occurrence。
- 事件合并：同一 `combine_window` 内的事件合并为一个 occurrence，payload 保留事件 id 列表与摘要；不丢事件事实，但只执行一次。

**理由**

时间与事件混在一个触发器会让 overlap/catch-up 语义无法定义；ChatGPT 明确限制二者互斥 [18]。默认 Coalesce 符合“个人助手要的是最新状态，而不是补跑十次旧状态”；但允许按触发器选择，因为有些任务每次都必须执行。手动 run 不推进周期，避免用户点一次“现在跑”把下一次定时吃掉（hermes 的 extra fire 设计 [7]）。

**依据**

[15][16][17][18][19][5][7][11]

**反面证据与应对**

- Coalesce 会丢失每个时间片的独立结果：需要逐片结果的触发器显式设为 `Queue`/`Once + Window`；UI 显示被合并的次数。
- Replace 可能丢失正在产生的证据：只对 refresh 开放，先 checkpoint、旧 Run 产物归档，且记录 `ReplacedBy`。
- 同一 Work 多触发器可能重复执行：occurrence 级 dedupe + lane 串行；事件触发器用 `dedupe_key`，时间触发器用 `scheduled_for`。
- 手动 + 周期同时命中：手动不覆盖周期 pending；两者都受 lane 串行约束。

**被否决的备选**

- 默认 `AllowAll`：同一 Work 并发多个 Run，违反 S3 且会互相覆盖。
- 默认 `BufferAll`：个人助手会积压大量过期任务。
- 手动 run 计入周期：用户点一次就少一次定时，反直觉。
- 时间+事件同一触发器：语义不可判定。

### D11. 持久 occurrence + launch intent；启动 at-most-once、收敛 at-least-once；`Unknown` 不自动重放

**决策**

状态机：

```text
Pending ──admit──> Ready ──intent──> Launching ──run bound──> Running ──terminal──> Settled
   │                  │                  │                         │
   ├─overlap/filter──> Skipped          ├─no executor evidence───> Ready（可安全重派，限次）
   ├─window expired──> Missed           └─executor evidence──────> Unknown
   └─cancel──────────> Canceled
```

- `occurrence_seq` 由调度器单调分配，不依赖墙钟；`occurrence_id`/`launch_id` 由系统生成。
- 幂等键：`sha256("kiana.trigger" || work_uid || trigger_id || seq || scheduled_for_ms || input_digest)`；事件触发器加入 `event_identity`，手动触发器加入 `manual_id`。
- 先写 `Occurrence(Pending)` + `LaunchIntent(Intent)`，再派发；派发后写 `Dispatched`，Run 绑定后写 `RunBound{run_id}`。
- `begin_run` 在 Work 账本内以 `launch_id`/`occurrence_id` 做唯一约束：重复调用返回 `Existing(run_id)`，不新建 Run。
- Run 终态由 runtime/账本写一次；调度器 `settle` 用 `(occurrence_id, attempt, terminal_digest)` CAS，重复 settle 幂等。
- 崩溃恢复规则：
  - 有 intent、无 executor 证据、无 run 记录 → 可安全重派，最多 `max_launch_attempts=2`，仍用同一幂等键。
  - 有 run 记录且非终态 → 接管/等待 owner；若 owner 已死且 lease 过期，按账本策略记 `Unknown` 或 `NeedsManualReconciliation`，不自动新建 Run。
  - 有 executor 证据（启动日志/进程）但无 run 记录 → `Unknown`，人工对账。
  - Run 已终态但 occurrence 未 settle → 用 run 终态补 settle，释放租约。
- **不承诺端到端 exactly-once**；承诺的是“同一 occurrence 不会启动两个 Run”和“终态最终会被记账”。外部副作用工具必须携带 `run_id + launch_id` 幂等 token；不支持幂等的工具在重试前必须人工确认。
- 去重记录保留到水位线（默认 30 天）；超过水位线的 occurrence 可压缩为计数，但触发器的 `last_seq/last_run_at` 永久保留。

**理由**

MillWheel 用系统 ID + dedup 实现 exactly-once 的流处理语义，但 dedup 只能在发送方停止重试后 GC [26]；Beldi 明确把 exactly-once 拆成 at-most-once 原子日志 + at-least-once intent 重放 [27]；通用结论是端到端严格 exactly-once 不存在 [50]。Kiana 现有 cron 在“已有 execution（无论 unknown 还是终态）都绝不重派”后直接推进下一次 [4]，这能防重复但会把 unknown 变成永久丢失。本文用 launch intent 把“可能已经启动”和“确定没启动”分开，既不重复也不丢账。

**依据**

[26][27][50][2][4][5][9][12]

**反面证据与应对**

- 多一次 intent 写会增加触发路径延迟：写 JSON 文档是毫秒级，且触发不在用户热路径；可接受。
- `Unknown` 需要人工，产品上不完美：UI 显示“可能已执行，需要确认”，给出 run 证据与对账按钮；这是诚实的最低成本。
- 外部工具不支持幂等：在 grant 中标记 `requires_idempotency`，不支持则禁止自动重试；只能 `Unknown` + 人工。
- 去重窗口过期后重放：水位线之前不再接受迟到的同一事件；事件源必须用新的 event id。

**被否决的备选**

- 失败就重试所有：会重复副作用。
- 永不重试（当前 cron 的语义）：unknown 永久丢失，用户不知道为什么没跑。
- 只靠内存去重：重启即丢。
- 端到端 exactly-once 宣传：做不到，且会误导用户。

### D12. 每触发器 catch-up 策略 + 100 次 missed 上限 + jitter；启动/唤醒时只补一次

**决策**

- `CatchUpPolicy`：`None`、`Once`、`Window{secs, max_slots}`。
- 默认：周期任务 `Once`；每日任务 `Window{24h, 1}`；高频巡检 `None`；一次性任务允许 `Window{24h, 1}`。
- 休眠/离线恢复时：
  - 先做 launch 对账，再补触发；补触发不与对账并发。
  - 每个触发器最多补 `max_slots` 次（默认 1），不按每个错过槽 fan-out。
  - 记录 `missed_count`，上限 100；超过后只执行最近一次并产生 `MissedOverflow` 告警，不停止触发器（K8s CronJob 的修正是“告警但仍启动最近一次” [16]）。
- deadline 锚点：`startingDeadline` 从 `scheduled_for`（期望时间）算，不从上次完成时间算（K8s 修正 [16]）。
- jitter：`scheduled_for += rand(0, min(interval*0.1, 60s))`；默认避开整点（在 cron 表达式上叠加 0–60s 偏移）；测试用固定种子。
- 时区：触发器必须存 IANA 时区；跨 DST 的“跳过/重复小时”按“本地墙上时间只触发一次”处理，记录 `DstAdjusted`；系统时区变化不改变已存触发器。
- 一次性任务 grace 默认 120 秒（沿用 Kiana 现有语义 [2]）；超过 grace 记 `Missed`，不执行。
- catch-up 的 occurrence 标记 `catch_up=true`，预算按一次计，不按错过次数计；用户可见“补跑”标签。

**理由**

hermes 的 missed 只补一次 [6]；Temporal 的 catch-up window 与 pause-on-failure 说明补跑是显式策略 [15]；anacron 的语义正是“错过就补一次，并记录 missed” [48]；K8s 的 100 次上限提供了有界告警 [16]。全量补跑（Airflow 式）在个人助手上会产生灾难性的 token 峰谷 [47]。

**依据**

[2][6][15][16][47][48][17]

**反面证据与应对**

- 用户可能希望每次日报都补：把策略开放为 `Window`，并显示补跑次数；默认仍保守。
- 长时间离线只补一次可能漏掉关键状态：PM 能看到 `missed_count` 与补跑标签，可手动逐次 run；系统不自动 fan-out。
- 时区/DST 复杂：首版只支持 IANA 时区 + 本地墙上时间语义；不提供“每个 DST 偏移都跑”的选项。

**被否决的备选**

- 每个错过槽都补：token 峰值不可控，且大多数任务只需要最新状态。
- 全局 120s–7200s clamp：当前 cron 的做法 [2]，不适合所有触发器。
- 静默跳过：用户不知道欠了什么。
- 超过 100 次就停掉触发器：K8s 的修正明确不是这样 [16]。

### D13. 事件先落 ingress，再去重/去抖/冷却/合并/限流；风暴时熔断并合并，不无限重试

**决策**

事件路径：

```text
webhook/connector
  → IngressAppend（持久化 event_id, source, subject, occurred_at, payload_digest）
  → Dedupe（默认 key = event_type:source:subject；显式 key 优先）
  → Debounce（移动 pending occurrence 的 scheduled_for）
  → Cooldown（窗口内抑制）
  → Combine（combine_window 内合并为一个 occurrence）
  → RateLimit（每触发器/租户/全局 token bucket）
  → Admission
```

- 入口先持久化再返回 `202 Accepted{event_id, occurrence_id?}`；`started=false`。查询状态才知道是否真正启动（Grok 的 200=accepted 语义 [20]）。
- 去重窗口默认 10 分钟；重复事件返回 `200 Duplicate`，不新建 occurrence。
- 去抖默认 0（关闭）；可选 1–60 秒；只移动待执行 occurrence，不取消已启动 Run。
- 冷却默认 0；可选；冷却期内的触发记 `Suppressed{cooldown}`，不排队。
- 合并窗口默认 60 秒（可配）；合并后保留所有 event id 与摘要，只执行一次。
- 限流默认：每触发器 60 次/小时、租户 300 次/小时、全局 720 次/天；可配置。超限返回 `429` + `retry_after`；内部连接器进入背压。
- 风暴熔断：当入口速率 > 10x EWMA 或待处理事件 > `storm_queue_threshold` 时，打开该 source 的熔断；只保留一个“风暴摘要” occurrence，停止逐事件派发，通知用户/PM。熔断需手动或冷却后半开。
- 顺序：同一 `subject` 按 ingress seq FIFO；不保证跨 subject 全局顺序。`occurred_at` 只作为 payload，不用于排序。
- 只处理触发器创建之后的事件；不回放历史（Grok 的约束 [20]）；需要历史回放时显式导入工具，不混入实时触发。

**理由**

cline 的事件 ingress 已经证明“先持久化、再去抖/去重”是可行路径 [13]；metastable failure 说明入口无限接收 + 重试会自我放大 [41]；ChatGPT/Grok 的速率与 accepted 语义提供了产品参照 [18][20]。Kiana 个人助手的事件量远小于聊天产品，但一次 GitHub/邮件风暴就足以打爆队列，所以必须有熔断。

**依据**

[13][18][20][41][9][11]

**反面证据与应对**

- 默认 10 分钟去重可能把两个合法事件当重复：key 含 subject 与事件类型，用户可调窗口；返回 `Duplicate` 时保留原 event id 供排查。
- 熔断可能漏掉重要事件：熔断期间保留摘要与计数，恢复后由用户选择是否逐条重放；不自动全量补。
- 60 次/小时对高频监控太紧：按触发器配置；默认值面向个人助手，不面向生产监控。
- 事件顺序：同 subject FIFO 足够；跨 subject 乱序是业务语义，不承诺。

**被否决的备选**

- 只按 `event_id` 去重：同一业务事件被不同 source 重发时会重复。
- 每个 webhook 立即 spawn 一个 Run：风暴时直接打爆。
- 无限队列 + 自动重试：metastable failure 的典型配方。
- 全局严格顺序：代价高且无必要。

### D14. 单 ticker + `scheduler_epoch` + launch grant；账本做最终校验；accepted ≠ started

**决策**

- 每个 `KIANA_HOME` 一个 `scheduler/.tick.lock`（flock）；只有持锁进程可以 tick 与派发。
- 调度器文档有 `scheduler_epoch`（单调递增）；每次进程重启/接管 +1。所有 grant 携带 `scheduler_epoch`，runtime 拒绝旧 epoch 的 grant。
- `LaunchGrant` 同时携带 Work 的 `owner_epoch`、每 lane 的 `fence`、`lease_expires_at_ms`；Work 账本 `begin_run` 校验：
  - `work_uid`/`lane` 匹配；
  - `owner_epoch` 是当前 epoch；
  - `launch_id` 未使用；
  - lease 未过期；
  - fence 大于该 lane 已见的最大值。
- 调度器不直接写 Work header 的 `state`/`active_run_id`/acceptance；只调用：
  - `begin_run(grant, occurrence_id, idempotency_key)`；
  - `set_run_control(work_uid, lane, pause|resume, expected_epoch, expected_revision)`；
  - `report_terminal(run_id, terminal, usage, evidence_digest)`。
- 对外 API 返回 `Accepted{occurrence_id}` 后立即返回；`started{run_id}` 通过事件/查询获得。webhook 的 2xx 只表示 accepted。
- 启动恢复顺序：
  1. 获取 ticker lock；
  2. 读调度器文档，`scheduler_epoch += 1`；
  3. 对账所有 `Launching/Running` occurrence 与账本 run；
  4. 恢复未完成的 pause/resume 控制；
  5. 计算 due 触发器并补跑；
  6. 开始新 tick。
- owner 死亡：调度器只通过账本 lease 判断；过期后按账本策略记 `Unknown`/`NeedsManualReconciliation`，调度器不擅自把 Run 标为失败。
- 审批等待期间保持 owner lease 心跳（不占 executor 槽）；owner 死亡导致 epoch 变化时，旧审批作废，必须重新审批（fail-closed）。
- 首版只支持单机单进程派发；跨进程/桌面 sidecar 只作为 P2，通过同一 scheduler 文档 + owner 进程 dispatch 端口扩展。

**理由**

Chubby 的 lease + sequencer 与 Kleppmann 的 fencing 结论一致：旧持有者的写必须被存储拒绝，不能靠“它应该已经退出” [35][49]。hermes 的 tick 锁 [5] 与 Kiana 现有 cron 的 owner fingerprint（pid + `/proc` starttime）[2] 提供了本地实现参照。Kiana 的 Work 账本已经有 owner/epoch/revision 的规划（02 模块 D6），调度器必须复用而不是另造一套。

**依据**

[35][49][5][2][1][12]

**反面证据与应对**

- flock 在 NFS 上不可靠：检测到非本地文件系统时 fail-closed，要求 `KIANA_HOME` 在本地盘；或使用 database lock 作为 P2。
- 单 ticker 是单点：ticker 死掉后已派发的 Work 仍能继续（owner 进程活着），只是新触发停摆；重启后按 D12 补跑。桌面端可用前台进程的 timer 作为 fallback，但不得在未持锁时派发。
- 审批在 epoch 变化后作废：用户体验差，但比旧审批放行到新 Run 安全；UI 明确提示“需要重新确认”。
- 账本与调度器双写：用 intent + idempotency key 让重复调用安全；不做跨文档事务，只做可对账的最终一致。

**被否决的备选**

- 每个会话一个调度器：无法保证全局唯一，重复派发。
- 只在内存里判断旧 owner：进程重启即失效。
- 调度器直接写 Work header：双写，破坏账本唯一权威。
- 把 accepted 当 started：用户会以为任务已经在跑，实际还在排队。

### D15. 并行的落点是 lane/子 Run，不是多个顶层 Run；v1 默认单 Worker，ledger 不支持 lane 时显式降级

**决策**

- 顶层 Work 仍只有一个 `active_run_id`；并行 Worker 是同一 Work 下的 `RunKind::Worker` 子 Run，带 `lane_id`、`parent_run_id`、`depth`。
- 调度器的准入单位是 `(work_uid, lane_id)`；每个 lane 串行，lane 之间可并行。
- v1 默认 `max_workers_per_work=1`；授权后默认 3；只读研究最多 5；Sub-PM 深度最多 2（与 07/08 模块一致）。
- 在 Work 账本尚未支持 lane 字段（schema v3）之前：
  - 调度器仍可计算 `max_parallel_effective`，但实际最多 1；
  - 需要并行的 `AdmissionRequest` 返回 `Reject{ParallelUnsupported}` 或 `Degrade{allowed_workers=1}`，不假装并行；
  - 不允许把多个 Worker 伪装成多个顶层 Run。
- 子 Run 继承父 Run 的取消树、预算、权限与验收上下文；子 Run 的产物归父 Work，不单独形成 Work。
- `max_parallel_effective` 由调度器根据容量、配额、写冲突与任务结构给出；PM 只能使用不能超过。
- 并行升级条件（首版拍板）：只有在评测中并行臂相对 PM+单 Worker 在 accepted-outcome latency 上显著更好，且 token 增幅在预算内，才默认开启；编码类写任务默认 1 个写者。

**理由**

Kiana 现状是“同一 Work 串行 Run，activeRunId 唯一”，跨 Work 并行多 Agent 未实现 [1]。用户又明确希望 PM 按需动态用人 [60]。直接放宽 `active_run_id` 会破坏账本不变量与验收绑定；把并发下沉到 lane/子 Run 是唯一不破坏“一个 Work 一个身份”的路径。Anthropic/Scaling Agent 的证据表明并行不是免费加速，默认单 Worker 更稳 [51][52]；08 模块也建议首版单 Worker、并行 2–3 起步 [8]。

**依据**

[1][8][51][52][53][60][61]

**反面证据与应对**

- lane 扩展需要账本 schema v3，若迟迟不落地，用户看不到并行：产品上明确“串行优先”，并提供评测数据；不用假并行糊弄。
- lane 之间可能写冲突：06 模块的写冲突检测必须先跑；同一工作区写锁串行，只读 lane 可并行。
- 子 Run 会增加账本复杂度：复用 02 的 `RunRecord{kind,parent_run_id,depth}`，不新增第二种运行记录。

**被否决的备选**

- 每个 Worker 一个顶层 Run：违反 `active_run_id` 唯一，验收与上下文绑定会混乱。
- Work 级不限并发：会打爆工作区与模型配额。
- 第一版就默认并行：评测证据不支持，且失败代价高。

### D16. 决策必须可解释；执行槽在 Run 终态释放，Work 活跃额度在独立验收后才释放

**决策**

- 每次 `admit/queue/reject/degrade/preempt/pause` 都写 `SchedulerDecisionRecord`：
  - 输入：band、weight、lag、wait_ms、deadline、capacity snapshot id、queue depth、persistent usage；
  - 选择：Admit/Queue/Reject/Degrade/Preempt/Pause；
  - 原因码、关联 occurrence/run、ETA 桶、scheduler_epoch；
  - 保留 30 天，支持 `kiana scheduler explain <work|occurrence>`。
- PM 的 `TeamAdmission` 返回有效并行度与每个 Worker 的 decision，PM 必须把拒绝原因转述给用户/上级。
- 资源释放分两类：
  - **执行槽**：Run 终态（Succeeded/Failed/Cancelled/TimedOut/Unknown 的确定部分）即释放，因为不再占 CPU/浏览器/model 并发。
  - **Work 活跃额度**：只有 `Accepted`/`Closed`/`Archived` 或用户明确放弃才释放；`Submitted`、`Rejected`、`NeedsManualReconciliation` 仍占额度，防止 PM 通过“说完成”释放配额。
- LLM-as-judge 只能作为验收信号之一，不能单独触发 Work 配额释放；验收模块必须提供绑定版本与证据的 `AcceptanceDecision`。
- 决策日志不记录完整 prompt/密钥；只记录摘要与 digest；敏感字段脱敏。

**理由**

MAST 的失败模式与 Anthropic 的多 Agent 观察都表明“自报完成”不可信 [53][51]；LLM judge 有位置/冗长/自我增强偏差 [54]。调度器如果按 PM 的“done”释放配额，Work 会通过误判完成获得更多资源，形成逆向激励。执行槽与 Work 额度分开，既不让已完成执行占机器，也不让未验收的 Work 逃避配额。

**依据**

[53][54][51][55][41][40]

**反面证据与应对**

- 验收可能很慢，Work 额度被长期占用：验收模块应有 SLA；用户可显式 `accept`/`abandon`；额度满时 UI 提示哪些 Work 在等验收。
- 决策日志量大：按 Work 聚合、保留 30 天、冷数据压缩；admission 只记录摘要，不记录全量容量明细。
- judge 偏差影响验收：验收模块负责校准；调度器只认 `AcceptanceDecision`，不自己判断。

**被否决的备选**

- Run 终态即释放 Work 额度：PM 有动机虚报完成。
- 只看 judge：偏差会直接变成资源分配偏差。
- 不记录决策：用户无法理解“为什么我的任务没跑”，也无法调参。

### 首版默认参数（拍板值，不是永久规格）

| 参数 | 默认值 | 理由/来源 |
|---|---|---|
| tick 间隔 | 500ms | Tiresias/Kairos 的量化思路 [24][31] |
| 调度量子（优先级冻结） | 500ms | 同上 |
| 决策延迟目标 | p95 < 100ms | 交互体验的内部 SLO |
| executor 槽 | 8，且受内存门控 | 沿用现有后台并发默认 [56] |
| sandbox 槽 | 与 executor 同数，懒分配 | 控制启动成本 |
| browser 槽 | 2 | 浏览器是重资源，且易污染 |
| 每 Work Worker | 1（默认）；授权 3；只读 5 | 08 模块与 Anthropic 证据 [8][51] |
| Sub-PM 深度 | 2 | 07/08 模块约束 |
| 活跃 Work/用户 | 20 | deer-flow 的 owner quota [10] |
| UserPinned 上限 | 3 | 防止所有 Work 都“紧急” |
| 全局 admission 队列 | 64 | 有界，防 metastable [41] |
| 每 Work pending | 1 | 合并新请求，避免自排队 |
| paused Work 上限 | 10 | 防僵尸 Work 占额度 |
| claim lease | 90s，30s 续租 | cline 的 90s lease [12] |
| 无进展阈值 | 600s | hermes progress 静默 [8] |
| 资源失败暂停阈值 | 2 次 | hermes failure_limit=2 [8] |
| 抢占等待 grace | 10s | 先等自然安全点 |
| 暂停 TTL | 7 天 | 超时进人工对账 |
| catch-up | 周期 `Once`；每日 `Window 24h`；高频 `None` | D12 |
| missed 上限 | 100 | K8s CronJob 修正 [16] |
| jitter | min(10% 间隔, 60s) | 避免整点尖峰 |
| 最小周期 | 5 分钟 | GitHub/Grok 的产品下限 [17][20] |
| 事件去重窗口 | 10 分钟 | D13 |
| 事件合并窗口 | 60 秒 | ChatGPT 的“合并邻近事件” [18] |
| 事件限流 | 每触发器 60/h，租户 300/h，全局 720/天 | ChatGPT/Grok 的量级 [18][20] |
| 决策日志保留 | 30 天 | 审计与成本平衡 |

## 数据结构与接口草图

> 所有落盘 JSON 必须走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`），保证数字格式与键序稳定；时间戳统一 `i64` 毫秒；ID 使用 UUID 字符串。以下为 Rust 风格伪代码，省略 `Serialize/Deserialize` 与错误样板。

```rust
// ===== 身份 =====
pub struct WorkUid(pub String);
pub struct LaneId(pub String);          // "main" 或 "lane-<n>"
pub struct TriggerId(pub String);
pub struct OccurrenceId(pub String);
pub struct LaunchId(pub String);
pub struct GrantId(pub String);
pub struct RunId(pub String);
pub struct RequestId(pub String);
pub struct EventId(pub String);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SchedulerEpoch(pub u64);
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnerEpoch(pub u64);

// ===== 优先级与资源 =====
pub enum PriorityBand {
    Interactive,
    UserPinned,
    Normal,
    Scheduled,
    BestEffort,
}

pub struct PriorityHint {
    /// 只有用户/租户配置可以设置；PM 传 None。
    pub user_band: Option<PriorityBand>,
    /// PM 只能在同带内微调，最多 +1；调度器会记录并校准。
    pub pm_urgency: Option<PmUrgency>,
    pub deadline_ms: Option<i64>,
    pub weight_hint: Option<u8>,
}

pub struct PmUrgency {
    pub level: u8,          // 0..=2，实际只取 0/1
    pub reason: String,     // 必填，进入决策日志
    pub evidence_digest: [u8; 32],
}

pub struct ResourceDemand {
    pub workers: u8,
    pub executor_slots: u8,
    pub sandbox: SandboxSpec,
    pub browser_slots: u8,
    pub model_class: ModelClass,
    pub est_input_tokens: u64,
    pub est_output_tokens: u64,
    pub est_duration_ms: u64,
    pub peak_memory_bytes: u64,
    pub disk_bytes: u64,
}

pub struct CapacitySnapshot {
    pub snapshot_id: u64,
    pub at_ms: i64,
    pub executor: PoolCapacity,   // total / used / reserved
    pub sandbox: PoolCapacity,
    pub browser: PoolCapacity,
    pub model: PoolCapacity,
    pub memory: MemoryCapacity,   // total / available / headroom
    pub disk: DiskCapacity,
    pub load_ewma: f32,
}

pub struct SchedulerView {
    pub work_uid: WorkUid,
    pub lane: LaneId,
    pub band: PriorityBand,
    pub queue_position: Option<u32>,
    pub eta: EtaBucket,
    pub paused: Option<PauseRef>,
    pub active_run_id: Option<RunId>,
    pub last_occurrence_seq: u64,
    pub scheduler_epoch: SchedulerEpoch,
}

// ===== 触发器与 occurrence =====
pub enum TriggerKind {
    Time(TimeSpec),
    Event(EventSpec),
    Manual, // 仅 run_now 使用，不持久化为周期触发器
}

pub struct TriggerSpec {
    pub trigger_id: TriggerId,
    pub work_uid: WorkUid,
    pub lane: LaneId,
    pub kind: TriggerKind,
    pub action: TriggerAction,
    pub overlap: OverlapPolicy,
    pub catch_up: CatchUpPolicy,
    pub band: PriorityBand,       // 用户可设 UserPinned/Normal/Scheduled/BestEffort
    pub enabled: bool,
    pub timezone: String,         // IANA，必填
    pub next_run_at_ms: Option<i64>,
    pub last_run_at_ms: Option<i64>,
    pub last_seq: u64,
    pub missed_count: u32,        // 封顶 100
    pub version: u64,
}

pub struct TimeSpec {
    pub cron: String,             // 5/6 段；最小周期 5 分钟
    pub jitter_ratio: f32,        // 默认 0.1
    pub max_jitter_ms: i64,       // 默认 60_000
}

pub struct EventSpec {
    pub source: String,
    pub filter: EventFilter,
    pub dedupe_key: Option<String>,   // 默认 event_type:source:subject
    pub debounce_ms: i64,
    pub cooldown_ms: i64,
    pub combine_window_ms: i64,
    pub rate_limit: RateLimit,
}

pub enum TriggerAction {
    AppendRun { template_digest: [u8; 32] },
    CreateWork { template_id: String, template_digest: [u8; 32] },
    FactRefresh { scope: FactScope, budget_ms: u64 },
}

pub enum OverlapPolicy {
    Skip,
    Coalesce,
    Queue { max_pending: u8 },
    Replace { require_checkpoint: bool },
}

pub enum CatchUpPolicy {
    None,
    Once,
    Window { secs: i64, max_slots: u16 },
}

pub struct Occurrence {
    pub occurrence_id: OccurrenceId,
    pub trigger_id: TriggerId,
    pub work_uid: WorkUid,
    pub lane: LaneId,
    pub seq: u64,                  // 每 lane 单调，系统分配
    pub scheduled_for_ms: i64,
    pub fired_at_ms: i64,
    pub source: OccurrenceSource,
    pub dedupe_key: [u8; 32],
    pub input_digest: [u8; 32],
    pub state: OccurrenceState,
    pub merged_event_ids: Vec<EventId>,
    pub launch: Option<LaunchIntent>,
    pub attempt: u8,
    pub catch_up: bool,
    pub terminal_at_ms: Option<i64>,
    pub version: u64,              // CAS
}

pub enum OccurrenceSource {
    Time,
    Event { event_id: EventId },
    Manual { manual_id: String },
    Recovery,
}

pub enum OccurrenceState {
    Pending,
    Ready,
    Launching,
    Running { run_id: RunId },
    Settled { run_id: RunId, outcome: RunOutcome },
    Skipped { reason: SuppressionReason },
    Missed { reason: MissedReason },
    Unknown { reason: UnknownReason, evidence_digest: [u8; 32] },
    Canceled { by: Actor },
}

pub struct LaunchIntent {
    pub launch_id: LaunchId,
    pub occurrence_id: OccurrenceId,
    pub idempotency_key: [u8; 32],
    pub phase: LaunchPhase,
    pub executor: Option<ExecutorFingerprint>,
    pub run_id: Option<RunId>,
    pub attempts: u8,
    pub last_error: Option<String>,
}

pub enum LaunchPhase {
    Intent,       // 已决定派发，尚未调用 runtime
    Dispatched,   // 已调用 runtime，尚未确认
    RunBound,     // 账本已存在 run
    Settled,      // 终态已记账
}

// ===== 准入与租约 =====
pub struct AdmissionRequest {
    pub request_id: RequestId,
    pub source: AdmissionSource,
    pub work_uid: WorkUid,
    pub lane: LaneId,
    pub owner_epoch: OwnerEpoch,
    pub run_template_digest: [u8; 32],
    pub demand: ResourceDemand,
    pub priority: PriorityHint,
    pub termination: TerminationCondition, // 必填；无终止条件直接拒绝
    pub budget: BudgetHandle,
    pub not_before_ms: Option<i64>,
}

pub enum AdmissionSource {
    Trigger { occurrence_id: OccurrenceId },
    PmTeam { decision_id: String },
    Manual { manual_id: String },
    Recovery,
}

pub enum AdmissionDecision {
    Admit {
        grants: Vec<LaunchGrant>,
        max_parallel_effective: u8,
    },
    PartiallyAdmit {
        grants: Vec<LaunchGrant>,
        deferred: Vec<DeferredWorker>,
        reason: RejectReason,
    },
    Degrade {
        grants: Vec<LaunchGrant>,
        action: DegradeAction,
        reason: RejectReason,
    },
    Queue {
        ticket: QueueTicket,
        position: u32,
        eta: EtaBucket,
        expires_at_ms: i64,
    },
    Reject {
        reason: RejectReason,
        retry_after_ms: Option<i64>,
        detail: String,
    },
}

pub enum EtaBucket {
    Immediate, // <1s
    Short,     // <30s
    Medium,    // <5min
    Long,      // >=5min
    Unknown,
}

pub enum RejectReason {
    QuotaExceeded,
    MemoryHardLimit,
    PoolUnavailable,
    QueueFull,
    DeadlineUnreachable,
    WorkNotRunnable,
    ParallelUnsupported,
    CapabilityDenied,
    SchedulerNotLeader,
}

pub enum DegradeAction {
    ReduceWorkers { to: u8 },
    DelayPrefetch,
    LowerModelClass { to: ModelClass }, // 仅契约允许时
}

pub struct LaunchGrant {
    pub grant_id: GrantId,
    pub scheduler_epoch: SchedulerEpoch,
    pub work_uid: WorkUid,
    pub lane: LaneId,
    pub occurrence_id: Option<OccurrenceId>,
    pub run_template_digest: [u8; 32],
    pub owner_epoch: OwnerEpoch,
    pub fence: u64,
    pub executor: ExecutorId,
    pub lease_expires_at_ms: i64,
    pub idempotency_key: [u8; 32],
    pub granted_at_ms: i64,
}

pub struct QueueTicket {
    pub ticket_id: String,
    pub band: PriorityBand,
    pub enqueued_at_ms: i64,
    pub virtual_start: f64,
}

// ===== 暂停/恢复 =====
pub struct PauseRequest {
    pub pause_id: String,
    pub reason: PauseReason,
    pub requested_by: Actor,
    pub ttl_ms: Option<i64>,
    pub checkpoint: bool,
}

pub enum PauseReason {
    UserPause,
    ApprovalWait,
    Preempted { by_work: WorkUid, by_band: PriorityBand },
    Quota,
    ResourcePressure,
}

pub struct PauseRef {
    pub pause_id: String,
    pub reason: PauseReason,
    pub paused_at_ms: i64,
    pub checkpoint_id: Option<String>,
}

pub struct ResumeRequest {
    pub resume_id: String,
    pub checkpoint_id: Option<String>,
    pub expected_fact_revision: Option<u64>,
    pub expected_workspace_revision: Option<u64>,
}

pub enum ResumeDecision {
    Admitted { grant: LaunchGrant },
    Queued { ticket: QueueTicket, eta: EtaBucket },
    Invalidated { reason: InvalidationReason },
    Rejected { reason: RejectReason },
}

pub enum InvalidationReason {
    FactChanged { changed: Vec<String> },
    WorkspaceChanged { expected: u64, actual: u64 },
    ContractChanged,
    OwnerSuperseded,
    CheckpointMissing,
}

// ===== 存储与端口 =====
pub trait SchedulerStore: Send + Sync {
    fn load(&self) -> Result<SchedulerSnapshot, SchedulerError>;
    fn commit(&self, expected_version: u64, ops: Vec<SchedulerOp>) -> Result<u64, SchedulerError>;
    fn append_decision(&self, record: &SchedulerDecisionRecord) -> Result<(), SchedulerError>;
    fn acquire_ticker_lock(&self) -> Result<TickerGuard, SchedulerError>;
}

pub trait LedgerPort: Send + Sync {
    fn validate_launch(&self, grant: &LaunchGrant) -> Result<(), LedgerError>;
    fn begin_run(&self, grant: &LaunchGrant, occurrence_id: &OccurrenceId) -> Result<RunId, LedgerError>;
    fn set_run_control(
        &self,
        work_uid: &WorkUid,
        lane: &LaneId,
        pause: Option<&PauseRef>,
        expected_epoch: OwnerEpoch,
        expected_revision: u64,
    ) -> Result<u64, LedgerError>;
}

pub trait DispatchPort: Send + Sync {
    fn dispatch(&self, grant: &LaunchGrant) -> Result<DispatchAck, DispatchError>;
    fn request_pause(&self, grant: &LaunchGrant, pause: &PauseRequest) -> Result<PauseAck, DispatchError>;
    fn probe(&self, launch_id: &LaunchId) -> Result<ProbeResult, DispatchError>;
}

pub trait BudgetPort: Send + Sync {
    fn reserve(&self, work_uid: &WorkUid, demand: &ResourceDemand) -> Result<BudgetReservation, BudgetError>;
    fn settle(&self, reservation: &BudgetReservation, actual: &UsageVector) -> Result<(), BudgetError>;
}

pub trait WorkScheduler: Send + Sync {
    fn admit(&self, req: AdmissionRequest) -> Result<AdmissionDecision, SchedulerError>;
    fn admit_team(&self, decision: TeamDecision, budget: BudgetRequest)
        -> Result<TeamAdmission, SchedulerError>;
    fn run_now(&self, trigger_id: &TriggerId, actor: Actor) -> Result<OccurrenceId, SchedulerError>;
    fn pause(&self, work_uid: &WorkUid, lane: &LaneId, req: PauseRequest) -> Result<PauseAck, SchedulerError>;
    fn resume(&self, work_uid: &WorkUid, lane: &LaneId, req: ResumeRequest) -> Result<ResumeDecision, SchedulerError>;
    fn cancel(&self, occurrence_id: &OccurrenceId, actor: Actor) -> Result<(), SchedulerError>;
    fn explain(&self, q: ExplainQuery) -> Result<Vec<SchedulerDecisionRecord>, SchedulerError>;
    fn status(&self) -> Result<SchedulerStatus, SchedulerError>;
}
```

### 状态转换约束（伪代码）

```rust
fn settle(occ: Occurrence, terminal: RunOutcome, usage: UsageVector) -> Result<Occurrence, Error> {
    // 只允许从 Launching/Running 进入终态；重复 settle 返回 Existing。
    match occ.state {
        OccurrenceState::Running { .. } | OccurrenceState::Launching => {}
        OccurrenceState::Settled { .. } => return Ok(occ), // 幂等
        _ => return Err(Error::IllegalTransition),
    }
    // 先与账本 run 终态核对；不一致则进入 Unknown，不覆盖。
    let run = ledger.get_run(&occ)?;
    if !run.is_terminal() { return Err(Error::RunNotTerminal); }
    if run.terminal_digest != terminal.digest { return Err(Error::EvidenceMismatch); }
    // CAS：expected_version 必须匹配；成功后释放执行租约、结算预算。
    store.commit(occ.version, vec![
        SchedulerOp::SettleOccurrence { occurrence_id: occ.occurrence_id, terminal },
        SchedulerOp::ReleaseLease { launch_id: occ.launch.launch_id },
        SchedulerOp::SettleBudget { usage },
    ])
}
```

### Work 账本的建议扩展（与 02 对齐）

```rust
// WorkHeader v3 只增加“调度引用”，不复制调度器状态。
pub struct WorkSchedulingRef {
    pub schema: u16,                    // 3
    pub trigger_ids: Vec<TriggerId>,
    pub active_lane_id: LaneId,
    pub last_occurrence_seq: u64,
    pub last_launch_id: Option<LaunchId>,
    pub pause: Option<PauseRef>,        // 由 set_run_control 写
    pub scheduling_revision: u64,       // 与调度器对账
}
```

- `band`、队列位置、ETA、容量不在 Work header 中；它们通过 `SchedulerView` 查询，避免双写。
- `pause` 必须在 Work header 中可见，因为 Context Builder/PM 需要知道当前 Work 是否被暂停；调度器通过 `set_run_control` 写，账本用 epoch/revision 校验。
- `RunRecord` 增加 `lane_id`、`occurrence_id`、`launch_id`，与 02 的 `RunKind::{TopLevel, Worker, SubPm}`、`parent_run_id`、`depth` 对齐。

## 与其他模块的接口

| 对端模块 | 方向 | 接口/事件 | 约束 |
|---|---|---|---|
| 02 work-ledger | Scheduler → Ledger | `validate_launch(grant)`、`begin_run(grant, occurrence)`、`set_run_control(pause/resume)` | 账本唯一权威；拒绝过期 epoch、重复 launch、未验收的额度释放 |
| 02 work-ledger | Ledger → Scheduler | `RunTerminal{run_id, outcome, usage}`、`OwnerChanged{work_uid, epoch}`、`ApprovalExpired` | 调度器只消费，不改写 |
| 05 pm-orchestrator | PM → Scheduler | `admit_team(TeamDecision, BudgetRequest)` | PM 不得自行 dispatch；返回 `max_parallel_effective` 与逐 Worker 决策 |
| 05 pm-orchestrator | Scheduler → PM | `AdmissionDecision`、`RejectReason`、`ResumeInvalidated` | PM 必须把拒绝/降级原因转述给用户 |
| 06 plan-task-graph | Plan → Scheduler | `parallel_candidates`、`write_conflicts`、`frontier` | 只作为准入输入；调度的唯一入口仍是 `admit` |
| 06 plan-task-graph | Scheduler → Plan | `begin_child_run`、`finish_child_run` | 同一节点串行 attempt；lane 并行受写冲突约束 |
| 07 worker-delegation | Scheduler → Delegation | `DelegationGrant{contract_id, work_uid, epoch, depth_remaining}` | 校验 depth/capability；不得越权扩大 Worker 数 |
| 08 worker-runtime | Scheduler → Runtime | `LaunchGrant`、`PauseRequest`、`Cancel` | Runtime 必须拒绝旧 `scheduler_epoch`/`owner_epoch` |
| 08 worker-runtime | Runtime → Scheduler | `CapacityReport`、`WorkerEvent`、`Terminal`、`CheckpointReady` | Terminal 只发一次；事件带 run_id/occurrence_id |
| budget-governor | 双向 | `reserve/settle`、`BudgetExceeded` | 预算否决优先于调度准入；调度器用 actual 做公平，不记账 |
| acceptance-gate | Gate → Scheduler | `AcceptanceDecision{work_uid, version, accepted}` | 只有 accepted/closed 才释放 Work 活跃额度 |
| context-builder | Scheduler → Context | `SchedulerView`（band、paused、queue、deadline） | Context 不参与准入；调度器不生成上下文 |
| human-attention | Scheduler → Attention | `TriggerMissed`、`WorkRejected`、`WorkPaused`、`UnknownOccurrence` | 只发事件，不投递 |
| kiana-durable | Scheduler → Durable | `JsonRecordStore`、timer host、flock | 所有 JSON 走 kiana-json；timer 回调必须重读状态 |
| kiana-config | Config → Scheduler | 默认参数、每触发器覆盖、env | 不把配置写进代码常量 |
| kiana-evals | Scheduler → Evals | 决策日志、occurrence 统计、指标 | 评测使用同一 DeepSeek 与同一验收 |

**调用顺序（普通 Run）**

```text
Trigger/Manual
  → Scheduler: occurrence + intent（持久化）
  → Scheduler: admit（容量、配额、优先级、公平）
  → Ledger: validate_launch(grant)
  → Budget: reserve
  → Runtime: dispatch(grant)
  → Ledger: begin_run(grant, occurrence)  // 幂等
  → Runtime: execute
  → Ledger: report_terminal(run)
  → Scheduler: settle(occurrence)
  → Budget: settle(actual)
  → Acceptance: decide
  → Scheduler: release Work quota（仅 accepted/closed）
```

**禁止事项**

- PM 直接调用 `DispatchPort` 或 `begin_run`。
- Runtime 在没有 grant 或 epoch 过期时启动。
- 调度器直接改 `WorkHeader.state`、`active_run_id`、acceptance。
- Budget 未 reserve 就 dispatch（预算是硬门，不是事后统计）。
- 在工具执行中途 pause/preempt。
- 用“judge 说完成”代替 `AcceptanceDecision` 释放 Work 额度。

## Kiana 现状差距与落地切入点

### 现状差距

| 现状 | 位置 | 差距 | 落地切入点 |
|---|---|---|---|
| Work 头没有调度字段；`active_run_id` 最多一个非终态 Run | `crates/kiana-session/src/subagent/work_store.rs` 的 `WorkHeader`、`active_run_id` 注释 [1] | 无法直接表达 lane、queue、priority、lease | 账本 schema v3 增加 `WorkSchedulingRef` 与 `RunRecord.lane_id`；调度器文档单独存触发/occurrence |
| 现有 cron 是 job 级调度，不是 Work 级 | `crates/kiana-coding-agent/src/cron/scheduler.rs` [2] | 先推进下一次再执行；unknown 永不重派；全局 catch-up 120s–7200s clamp | 用 `TimeTrigger` 适配器包装；把执行状态迁到 occurrence/launch intent；修正 unknown 语义 |
| 现有 cron 的 `recover_pending`：owner 死记 Unknown，已有 execution 绝不重派 | 同文件 `recover_pending` 与 line ~315 [4] | 防重复但会把 unknown 变成永久丢失 | 用 launch intent 区分“确定未启动”和“可能已启动”；只有前者可安全重派 |
| 后台任务只有一个进程级 Semaphore，默认 8，FIFO，所有 session 共享 | `crates/kiana-session/src/background/mod.rs` [56] | 无 Work 公平、无池、无配额、无优先级 | 把 `acquire` 换成 `scheduler.admit`；Semaphore 保留为 executor 容量 provider |
| Work 只有单一 timeout，没有 pause/checkpoint/resume | `crates/kiana-session/src/agent_session/work_lifecycle.rs` [57] | 用户暂停/接管没有状态机；恢复无事实校验 | 在 agent loop 的 step 边界插入 `PauseController`；实现 `PauseRef`/`ResumeDecision` |
| timer 的 disarm 是 FnOnce，drop 不取消，回调可能已越过标志 | `crates/kiana-durable/src/timers.rs` [3] | 每个 Work 一个 timer 会重复派发 | 单 ticker + 单最早到期 timer；回调重读状态 + CAS |
| 没有事件 ingress/trigger 存储 | 无对应模块 | 事件触发、去重、风暴抑制都缺 | 新 `kiana-scheduler` 的 `trigger.rs`/`event.rs`；调度器文档 |
| 没有资源池、租约、cgroup 集成 | 仅有工作区隔离（subagent isolation），不是资源限制 [61] | 一个 Work 可打满内存/浏览器；OOM 连带 | 新 `kiana-scheduler::pool` + 沙箱/进程组适配；P1 上 cgroup |
| 没有 Work 级活跃配额与验收释放语义 | 账本只记录状态，不记录配额 | PM 可以说 done 释放资源 | 调度器 + acceptance-gate 接口；D16 |
| 没有决策日志/explain/SLO | 无 | 用户无法理解为何没跑 | `SchedulerDecisionRecord` + CLI `scheduler explain` |
| 没有 lane/子 Run 并行 | `WORK-DOMAIN-MODEL.md` 明确“跨 Work 并行多 Agent 未实现” [1] | 动态员工无法落地 | 账本 v3 + 调度器 lane；v1 显式串行 |

### 新 crate 与依赖方向

新增 `crates/kiana-scheduler/`，只依赖 `kiana-json`、`kiana-durable`、基础类型（时间、ID、错误），**不依赖** `kiana-session`、`kiana-coding-agent`、`kiana-tui`。理由：

- 调度器必须能在没有 TUI/会话的情况下运行（未来 daemon、host、测试）；
- 避免 `kiana-session` 与 `kiana-coding-agent` 互相依赖；
- 账本/运行时通过 trait 端口注入，便于 fake 测试。

模块划分：

```text
crates/kiana-scheduler/src/
  lib.rs          // 对外 API 与错误
  types.rs        // ID、band、resource、occurrence、grant
  trigger.rs      // cron/event/manual 解析与下次触发
  occurrence.rs   // 状态机、幂等键、settle
  admission.rs    // 四级限额、决策、降级
  priority.rs     // 带、aging、WFQ、dominant share
  pool.rs         // executor/sandbox/browser/model 池
  lease.rs        // ticker lease、fence、grant 校验
  recover.rs      // 启动对账、crash matrix
  store.rs        // SchedulerStore trait + JsonSchedulerStore
  decision.rs     // 决策日志、explain
  testkit.rs      // fake clock/ledger/runtime/budget（cfg(test) 或 feature）
```

适配层：

- `crates/kiana-session/src/subagent/scheduler_bridge.rs`：`LedgerPort`/`DispatchPort` 的会话侧实现；把 `LaunchGrant` 转成 `begin_run`，把 `PauseRequest` 转成 step 边界控制。
- `crates/kiana-session/src/background/mod.rs`：后台任务启动改为 `admit`；保留 Semaphore 作为 executor 池容量来源。
- `crates/kiana-coding-agent/src/cron/`：`TimeTriggerDriver` 适配器；旧 `CronJob` 迁移为 `TriggerSpec`/`SystemJob`；保留只读 shadow 一版。
- `crates/kiana-coding-agent/src/scheduler_runtime.rs`：进程 ticker 的启动、shutdown、健康检查。
- `crates/kiana-config/src/settings/scheduler.rs`：默认参数与每触发器覆盖；env 只做调试覆盖，不作为产品配置。
- `crates/kiana-interactive/.../commands/`：`/work pause|resume|pin|run-now`、`/scheduler status|explain`。
- `crates/kiana-evals/`：调度评测臂与指标导出。
- `crates/kiana-telemetry/`：admission/queue/occurrence 指标。

### 分阶段落地

**P0 基础（先跑通单 Work）**

1. 新建 `kiana-scheduler`：类型、状态机、fake clock、内存 store、JSON store、ticker lock。
2. 实现 `TimeTrigger` + `AppendRun` + `run_now`；接现有 cron job 的只读 shadow 对比。
3. 实现 `admit` 的最小版本：executor 槽 + 每 Work 1 个 Worker + 全局/Work 队列；不做抢占。
4. 实现 `Occurrence/LaunchIntent` 与启动对账；修掉“unknown 永不重派”。
5. 决策日志与 `explain` 最小可用；CLI `scheduler status`。

**P1 与账本/运行时打通**

1. Work 账本 schema v3：`WorkSchedulingRef`、`RunRecord.lane_id/occurrence_id/launch_id`；与 02 模块联合评审。
2. `begin_run`/`set_run_control`/`report_terminal` 接入；epoch/fence 校验。
3. 后台任务改走 `admit`；引入 executor/browser/model 池与内存门控。
4. 用户 pause/resume/takeover；step 安全点；checkpoint 接口（先只存上下文，工作区快照 P2）。
5. 事件 ingress + 去重/去抖/限流；先接一个连接器做端到端。

**P2 并行与资源隔离**

1. lane/子 Run：`RunKind::Worker`、`parent_run_id`、`depth`；PM 的 `TeamDecision` 按 lane 准入。
2. 每 Work cgroup/进程组、沙箱槽隔离、浏览器 profile 隔离；OOM 测试。
3. 抢占（默认关闭）与优先级继承；用评测决定是否默认开启。
4. 桌面端/daemon 的 owner 进程 dispatch 端口；不改变单 ticker 不变量。

**P3 强化**

1. microVM/强隔离 profile；跨平台 fallback 矩阵。
2. 分布式/多机调度（非首版目标，但保留 `SchedulerStore` 抽象）。
3. 全量评测与参数校准。

### 迁移与回滚

1. 新建 `KIANA_HOME/scheduler/scheduler.json`（版本化），先只读导入现有 cron job：`legacy_job_id → TriggerId`，`next_run_at` 对齐。
2. Shadow 期：旧 cron 仍执行，新调度器只计算并记录“本应触发什么”；每天产出 diff（下次时间、错过数、预期执行次数）。
3. 切换：新调度器成为唯一执行者；旧 cron 代码保留一个 release 的 feature flag；执行记录仍写旧 store 以支持回滚。
4. Work 账本 v2→v3：只加字段，不删字段；默认 `lane_id="main"`；旧 Run 迁移为 `kind=TopLevel`；保留回滚脚本。
5. 任一阶段失败：停新 ticker，恢复旧 cron，调度器文档保留供对账；不删除旧 job/occurrence。

## 验证与评测

### 确定性测试（fake clock + fake ports）

| 测试 | 断言 | 对应决策 |
|---|---|---|
| `admission_bands_prevent_background_blocking` | 持续交互负载下，后台 Work 在 `max_wait` 内至少获得一个槽；交互 p95 不被后台拖慢 | D2/D4 |
| `pm_urgency_cannot_cross_band` | PM 报最高紧急，仍只能在同一带内 +1；跨带请求被记录并拒绝 | D2 |
| `quota_rejects_not_queues` | 超过 20 个活跃 Work 时返回 `QuotaExceeded`，队列长度不变 | D5 |
| `memory_gate_blocks_dispatch` | 可用内存低于 demand+headroom 时返回 `Queue`/`Reject`，不启动 | D5 |
| `one_active_run_per_lane` | 并发两个 admit 同一 lane，只有一个 grant；另一个得到 `Queue`/`AlreadyRunning` | S3/D10 |
| `trigger_overlap_matrix` | Skip/Coalesce/Queue/Replace 在活动 Run 下的状态与产物符合表 | D10 |
| `manual_run_does_not_advance_schedule` | 手动 run 后 `next_run_at` 不变，`last_run_at` 不变 | D10 |
| `catch_up_once_after_offline` | 离线 30 天、日触发器只补 1 次，`missed_count=30`（封顶 100） | D12 |
| `missed_overflow_warns_not_stops` | 错过 150 次仍执行最近一次，产生告警 | D12 |
| `event_dedupe_debounce_cooldown` | 同一 subject 重复事件只产生 1 个 occurrence；冷却期抑制有原因 | D13 |
| `event_storm_breaker` | 10k 事件在 1 分钟内到达，队列有界、熔断、只产生摘要 occurrence | D13 |
| `unknown_never_auto_replays` | owner 死亡且 run 可能已启动 → `Unknown`，重启后不新建 Run | D11 |
| `safe_launch_retry_after_crash_before_run` | 只有 intent 无 run/executor 证据 → 用同一幂等键重派，最多 2 次 | D11 |
| `pause_idempotent` | 同一 pause_id 重复请求只产生一个 checkpoint；不同 reason 合并取最强 | D7 |
| `resume_revalidates_facts` | 事实版本变化 → `Invalidated`，不继续；工作区变化 → 快照或重规划 | D7 |
| `no_preempt_mid_tool` | 工具执行中收到抢占，等到工具结束/安全点；无重复副作用 | D7 |
| `lease_fencing_rejects_stale_writer` | 旧 `owner_epoch`/`scheduler_epoch` 的 `begin_run`/settle 被账本拒绝 | D14 |
| `ticker_singleton` | 两个进程抢锁，只有一者 tick；另一个不派发 | D14 |
| `timer_disarm_race_no_duplicate` | disarm 后回调仍可能执行，但重读状态后不重复派发 | D3 |
| `priority_inheritance_lock` | 高带等待低带持有的写锁，持有者临时继承，释放后恢复 | D7 |
| `work_quota_released_only_on_acceptance` | Run 成功但验收拒绝，Work 额度不释放；验收接受才释放 | D16 |

### 崩溃注入矩阵

| 崩溃点 | 预期恢复 |
|---|---|
| 事件写入前 | 重新投递；无 occurrence；dedupe 不误判 |
| ingress 后、occurrence 前 | 事件行存在；重投 dedupe 命中；不产生 Run |
| occurrence 后、intent 前 | Pending；重新准入；同一 occurrence_id，不重复 |
| intent 后、dispatch 前 | Intent；无 executor 证据 → 同 key 重派；有证据 → Unknown |
| dispatch 后、begin_run 前 | 查 executor；无 run 且无执行证据 → 重派；有执行证据 → Unknown |
| begin_run 后、ack 前 | 账本已有 run；接管，不再派发 |
| Run 终态后、settle 前 | 用 run 终态补 settle；释放 lease；不重复记账 |
| settle 后、通知前 | 通知重试；occurrence 不变；预算只结算一次 |
| pause checkpoint 写到一半 | checkpoint 原子替换；恢复旧或新，不读半文件 |
| ticker 进程死亡 | 锁释放；新 ticker epoch+1；先对账再补触发 |
| 时钟回拨/前跳 | occurrence_seq 单调；missed 按墙钟但有界；timer 用单调时钟 |
| JSON 写一半 | 临时文件 + fsync + rename；启动忽略临时文件 |

### 属性测试与模型检验

- 使用属性测试生成随机 trigger/overlap/事件序列，断言：
  - 每 lane 最多一个非终态 Run；
  - occurrence_seq 每 lane 单调；
  - 每个 occurrence 最多一个 `LaunchIntent` 进入 `RunBound`；
  - 每个 `Settle` 只发生一次；
  - 队列长度不超过上限；
  - 公平性：任意 Work 的等待时间有上界（在负载可行时）。
- 对状态机做穷举/模型检验（可用 Rust 状态机测试或 loom 仅用于并发原语）验证无非法转换、无死锁。
- 用 `insta` 快照固定 `SchedulerDecisionRecord` 的序列化字节（kiana-json），防止格式漂移。

### 评测设计（可证伪）

**三臂**（同一 DeepSeek 模型、同一仓库快照、同一验收门）：

1. 单 Agent（无 PM/Worker）。
2. PM + 单 Worker（默认）。
3. PM + 按需并行（调度器 lane）。

**调度策略消融**：

- FIFO vs 带内 WFQ vs 带内 WFQ + 抢占；默认单 Worker vs 并行。
- 任务集包含：长编码任务、只读研究、交互插入、定时巡检、事件风暴、离线恢复。

**指标**：

| 类别 | 指标 | 用途 |
|---|---|---|
| 结果 | 独立验收率、误判完成率（PM 说 done 但验收失败） | 主指标，防止用速度换质量 |
| 时间 | accepted-outcome latency p50/p95、总 wall-clock | 用户体感 |
| 成本 | 总 token、token/accept、slot-time、wasted token（被抢占/暂停丢弃） | 用户明确要求比较总成本 |
| 调度 | 队列等待 p50/p95、最长饥饿时间、missed 率、重复启动率、unknown 率、抢占率、恢复失效率 | 模块自身健康 |
| 资源 | OOM 次数、内存峰值、executor/browser 利用率、ETA 误差 | 容量与背压 |
| 触发 | 事件去重命中、抑制原因分布、风暴熔断次数、补跑次数 | 触发正确性 |

**失败阈值（先拍板，避免事后找理由）**：

- 带内 WFQ 相比 FIFO：后台最长等待下降 ≥50%，accepted-outcome latency 不劣化 >5%，token 不增加 >10%；否则回退 FIFO + 简单配额。
- 抢占默认开启的门槛：恢复失效率 <20%，被抢占 Work 的 wasted token <15%，且交互 p95 改善 ≥20%；否则默认关闭。
- 并行默认开启的门槛：并行臂相对 PM+单 Worker 的 accepted-outcome latency 改善 ≥20%，token 增幅 ≤30%，验收率不下降；否则默认单 Worker。
- 调度开销门槛：`admit` p95 <100ms，tick CPU <1%，调度器导致的额外 wall-clock <5%。
- 触发正确性门槛：故障注入下重复启动 = 0、应当补跑的 missed 漏补 = 0、事件去重误杀合法事件 <0.1%。
- 隔离门槛：OOM 注入下其他 Work 成功率不受影响（对照差异 <2 个百分点）。

**报告方式**：按任务结构分层报告（顺序编码/可分解研究/交互密集），不只报平均；每个臂给出配对差值、置信区间与失败案例；所有原始 decision log 与 occurrence 统计归档，供复核。

## 未解决风险

| 风险 | 为什么危险 | 缓解 | 何时重新评估 |
|---|---|---|---|
| 单进程 `LocalSet` 与常驻 daemon 的冲突 | 调度器不能直接跨进程启动一个属于别的会话的 `!Send` 状态；桌面 sidecar 尚未在 workspace 内 | 调度器与执行端口解耦；首版只支持 owner 进程内 dispatch；P2 再接 host/sidecar；跨进程只通过账本 + 队列 | 做桌面端时 |
| 暂停/恢复代价无实证 | AgentRewind 未报告 checkpoint 存储/延迟；工具副作用不可回滚 | 只在安全点、仅用户暂停/审批等待默认 checkpoint；抢占默认关闭；用评测决定 | P1 实现后 |
| PM 自报博弈 | 虽然限制在带内，PM 仍可能长期报 +1，导致带内不公平 | 记录 urgency 与实际收益，按 Work 校准；连续误报降权；用户可审计 | 有 2 周运行数据后 |
| `Unknown` 的人工成本 | 可能已执行但无记录；用户需要人工确认 | UI 显示证据与建议；提供“确认已执行/确认未执行”按钮；对账后写回 | P0 交付时 |
| 事件风暴/元稳定失败在个人助手场景的形态未知 | 研究来自云服务；个人助手可能被邮件/GitHub 风暴打爆 | 有界 ingress、熔断、限流、合并；混沌测试；默认低速率 | 接入第一个高频连接器后 |
| 非 Linux 隔离弱 | cgroup/进程组能力不同；强隔离可能不可用 | `strong_isolation` profile 不可用则拒绝；文档明确 fallback；P2 评估 microVM/Job Object | 跨平台发布前 |
| 单 ticker 单点 | ticker 死亡导致新触发停摆 | 启动对账、前台 timer fallback（不持锁不派发）、健康检查、桌面端看守 | P0 |
| Work 账本 lane 扩展不落地 | 并行无法实现，用户可能觉得“动态员工”是假的 | v1 明确串行；`ParallelUnsupported` 类型化；把 lane 作为 P1 硬依赖 | 账本 v3 评审时 |
| 抢占收益可能为负 | 恢复可能作废大量工作；没有 Agent 场景实证 | 默认关闭；只在评测达标后开启；可按 Work 类型开关 | 评测后 |
| ETA 不可靠 | Agent 任务成本方差大；假精度会损害信任 | 只给粗桶/Unknown；不承诺分钟；UI 用“预计”措辞 | 始终 |
| 预算与公平双账不一致 | budget-governor 的 actual 与调度器 UsageVector 可能偏差 | 以 budget actual 为准；每日对账；差异 >10% 告警 | P1 |
| 验收模块用 judge 偏差影响配额 | Work 可能因 judge 偏好获得更多资源 | 调度器只认 `AcceptanceDecision`；验收模块需独立校准；定期审计 | 验收模块上线时 |
| 时区/DST 语义争议 | 用户可能期望“每个本地 9 点”而不是“每个 UTC 9 点” | 存 IANA，按本地墙上时间；DST 只触发一次并标记；UI 显示时区 | P0 |
| 旧 cron 迁移改变行为 | unknown 语义、catch-up clamp、手动 fire 都可能变化 | shadow 对比、feature flag、保留旧 store 一个 release、回滚脚本 | 迁移期 |
| 决策日志增长 | 30 天 × 多 Work × 多决策可能很大 | 摘要化、按 Work 聚合、冷数据压缩、可配置保留 | P1 |
| 跨 Work 缓存污染 | TVCACHE 需要完整历史/工作区版本键；实现错会读错结果 | 默认只读 + 内容寻址；工具缓存按完整历史键；关闭跨 Work 可变缓存 | P2 |

## 参考文献

> 核查状态：`已核实` 表示按给定 checks 与 locator 核对通过；`修正` 表示原 finding 有误，本文使用修正后内容；`未核实` 只出现在附录，不支撑决策。本地 `reference_project` 引用已抽查 [5]（`scheduler_tick.py:64-90`）与 [9]（`scheduled_tasks/sql.py:439-495`）。

1. [已核实] Kiana Work 领域模型与 v2 账本。`/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §3/§5/§11；`crates/kiana-session/src/subagent/work_store.rs:1-14,309-411,413-460,977-1025,1093-1101,1199-1208`（owner 唯一写者、`active_run_id` 最多一个非终态 Run、引用只读）。
2. [已核实] Kiana 现有 cron 调度器。`crates/kiana-coding-agent/src/cron/scheduler.rs:14-36,53-55,208-219,283-351,389-405,470-491`；`crates/kiana-coding-agent/src/cron/store.rs:155-194,368-378`（tick 顺序、pending_slot、catch-up、ProcessFingerprint）。
3. [已核实] Kiana durable timer 契约。`crates/kiana-durable/src/timers.rs:23-38,51,112-156,183-193,270-295`（`Disarm` 为 `FnOnce`、drop 不取消、回调可与 disarm 竞争、长延迟分段、`MAX_TIMER_DELAY=2_147_483_647`）。
4. [已核实] Kiana cron 的“已有 execution 绝不重派”反例。`crates/kiana-coding-agent/src/cron/scheduler.rs:315`；同文件 `recover_pending`；`crates/kiana-durable/src/timers.rs:25,51,130`。
5. [已核实] hermes-agent 调度 tick。`reference_project/hermes-agent/cron/scheduler_tick.py:64-90,100-118`（抽查 64-90：先 `_advance_or_drop_recurring`，再处理 due）；`occurrences.py:64-89`；`jobs.py:2693-2750`（tick 锁）；`constants.py:9-17`。
6. [已核实] hermes missed 语义。`reference_project/hermes-agent/cron/missed_runs.py:3-41,95`；`AGENTS.md:26-27`。
7. [修正] hermes 手动 extra fire。`reference_project/hermes-agent/cron/extra_fire.py:1-14,38-56,81-90`；`jobs.py:2215`（RESTORE_KEY 写入）；claim 时 pop 并写 extra_slot；修正点：manual 不消耗 occurrence/repeat budget 成立，但 RESTORE_KEY 由 `trigger_job` 写入。
8. [已核实] hermes 存活性与自动暂停。`reference_project/hermes-agent/cron/scheduler_liveness.py:30-76`；`AGENTS.md:21-22`；`kanban_db_dispatch.py:360-386,513-553`（progress 静默超时、failure_limit=2）。
9. [已核实] deer-flow `SKIP LOCKED` 认领与 lease。`reference_project/deer-flow/backend/packages/harness/deerflow/persistence/scheduled_tasks/sql.py:439-493`（抽查 439-495：enabled + lease 过期、按 `next_run_at,id`、`with_for_update(skip_locked=True)`、置 running）；迁移 `0007:108-121`、`0015:59`、`0022:25-32`。
10. [已核实] deer-flow owner quota。同文件 `sql.py:32,122-134,192-193`（owner 活跃任务上限 20）。
11. [已核实] deer-flow occurrence/finalization。`.../scheduled_tasks/projection.py:19-41`；`finalization.py:42,67-109,112-193`；`sql.py:317-326,874-905`；`model.py:44`（同一 active run 唯一、没有未认领 occurrence 时清理、连续 3 次未达预期暂停）。
12. [已核实] cline cron runner 与 lease/fence。`reference_project/cline/src/core/task/tools/handlers/cron-runner.ts:29-31,56-57,261-277`；`sqlite-cron-store.ts:1602-1621,1635-1743`（BEGIN IMMEDIATE、90s lease、token fence、capacity 检查）。
13. [已核实] cline 事件 ingress。`reference_project/cline/src/core/task/tools/handlers/cron-event-ingress.ts:24-28,87-89,220-267,305-359`；`sqlite-cron-store.ts:1463-1497`（去重、去抖、合并）。
14. [已核实] DBOS 队列。`reference_project/dbos-transact-py/dbos/_client.py:711-750`；`_sys_db.py:5529-5744,5911-5965`；`_enqueue_options.py:44-57,98-101`；`_context.py:46-47`（多层并发、滚动限流、幂等去重、skip locked）。
15. [已核实] Temporal Schedules。https://docs.temporal.io/schedule（六种重叠策略、catch-up window 默认 1 年/10s、paused 仍占配额、pause-on-failure）。
16. [修正] Kubernetes CronJob。https://kubernetes.io/docs/concepts/workloads/controllers/cron-jobs/ ；修正点：错过的 100 次不是硬停，而是只保留最近一次并告警；`startingDeadlineSeconds` 从期望创建时间算，不是从上次完成算；并发策略只作用于同一 CronJob。
17. [已核实] GitHub Actions concurrency。https://docs.github.com/en/actions/reference/workflows-and-actions/using-concurrency （同一 group 1 running + 1 pending；`queue: max` 最多 100；FIFO；与 cancel-in-progress 不兼容）。
18. [已核实] ChatGPT/Codex 定时任务。https://help.openai.com/en/articles/10291617-scheduled-tasks-in-chatgpt ；https://learn.chatgpt.com/docs/scheduled-tasks （活跃上限 3/5/10/15；事件 30/h、720/天；时间与事件互斥；合并邻近事件）。
19. [已核实] Devin Automations。https://docs.devin.ai/product-guides/automations （多触发器 OR；可选队列，满时丢弃；50/h；Slack 150/h）。
20. [已核实] xAI Grok routines。https://docs.x.ai/docs/guides/routines （最小 5 分钟；50 routine/Bot；300/h；单 routine 200/h；webhook 200=accepted；新触发只影响未来）。
21. [修正] Borg。https://research.google/pubs/pub43438/；`/tmp/schedpapers/borg.txt`。修正点：只有 production 带禁止带内抢占；其他带可细粒度抢占；quota 在准入时直接拒绝，不是排队。
22. [修正] DRF。https://www.usenix.org/conference/nsdi11/technical-sessions/presentation/ghodsi；`/tmp/schedpapers/drf.txt`。修正点：大任务 DRF 65s vs CPU-fair 173s；小任务 DRF 25s，3/4/5/6 slot 为 61/39/35/56s；35/91 是完成数；DRF 不保护交互延迟。
23. [修正] Sparrow。https://doi.org/10.1145/2517349.2522730；`/tmp/schedpapers/sparrow.txt`。修正点：12% 是响应时间高于理想，不是吞吐；late binding 最高 45%、平均 14%；采样在调度器侧、每 priority/user 队列。
24. [修正] Tiresias。https://www.usenix.org/conference/nsdi19/presentation/gu；`/tmp/schedpapers/tiresias.txt`。修正点：2DAS 的维度是空间（GPU 数）与时间（已服务时间）；等待只用于防饿死提升；优先级在固定间隔重算并冻结。
25. [已核实] Ray。https://www.usenix.org/conference/osdi18/presentation/moritz （两级调度；60 节点 >1M tasks/s；100 节点 1.8M；100M 任务 54s）。
26. [修正] MillWheel。https://research.google/pubs/pub41378/；`/tmp/schedpapers/millwheel.txt`。修正点：timer 可用墙钟或 low watermark；dedup 在发送方停止重试后 GC；sequencer 使旧 worker 失效，不是数值比较。
27. [修正] Beldi。https://www.usenix.org/conference/osdi20/presentation/lu；`/tmp/schedpapers/beldi.txt`。修正点：exactly-once = at-most-once 原子日志 + at-least-once intent 重放；intent 是实例参数。
28. [修正] Autellix。https://arxiv.org/abs/2502.13965；`/tmp/schedpapers/autellix.txt`。修正点：等待/服务比 ≥β 提升到 Q1；8x/5x/15x 取决于负载；没有“开销高于 vLLM-opt”的结论；18x fewer swaps 成立。
29. [修正] Justitia。https://arxiv.org/abs/2510.17015；`/tmp/schedpapers/justitia.txt`。修正点：agent 级虚拟时间；MLP 预测服务成本；<10ms 所有场景；92% agents；26% 最坏情况。
30. [已核实] AIOS。https://arxiv.org/abs/2403.16971 （默认 RR；250 并发；context snapshot）。
31. [已核实] Kairos。https://arxiv.org/abs/2508.06948 （0.5s 调度槽；内存感知；优先级预测）。
32. [修正] AgentRewind。https://arxiv.org/abs/2608.14380。修正点：81.4 vs 94.3 是同一模型 checklist progress；rewind memory 汇总被否定假设；上下文+环境 checkpoint。
33. [修正] Firecracker。https://www.usenix.org/conference/nsdi20/presentation/agache。修正点：1400 行仅是 virtio block；VMM 约 5 万行 Rust；启动 <125ms、<5MB、150/s。
34. [已核实] SEDA。https://doi.org/10.1145/502034.502057 （1024 客户端 201 Mbps vs 173/173；最大 3.9s vs 93.7/37.4s；5s 阈值下 98% 拒绝）。
35. [已核实] Chubby。https://www.usenix.org/conference/osdi06/technical-sessions/presentation/burrows （master lease 数秒；sequencer；ephemeral；coarse-grained）。
36. [已核实] Mars Pathfinder 优先级反转。https://www.cs.cornell.edu/courses/cs614/2004sp/papers/priority.pdf （个人事故记述，非 NASA 官方）。
37. [已核实] EEVDF。https://lwn.net/Articles/925371/ （lag 资格、virtual deadline、latency-nice 四维）。
38. [已核实] Just Ask for Calibration。https://arxiv.org/abs/2305.14975 （verbalized confidence 约 50% 相对 ECE 降低，仍校准差）。
39. [已核实] VTC。https://arxiv.org/abs/2401.00588 （token 时间公平；工作守恒；2x 服务差）。
40. [修正] Google SRE Handling Overload。https://sre.google/sre-book/handling-overload/。修正点：最多三次尝试包含第一次；10k CPUs 是超卖；重试放在拒绝层之上；每客户端重试预算 <10%；按资源而非 QPS 估算容量。
41. [已核实] Metastable Failures。https://www.usenix.org/conference/osdi22/presentation/huang （22 起事故、11 组织；AWS 4/15）。
42. [修正] Kubernetes 内存资源。https://kubernetes.io/docs/concepts/configuration/manage-resources-containers/。修正点：原文没有“会影响其他容器”的句子；可用表述是 OOMKilled 退出码 137，无 limit 可能被节点 OOM killer 杀死。
43. [已核实] TVCACHE。https://arxiv.org/abs/2602.10986 （70% 命中、6.9x 加速；完整工具历史键控）。
44. [已核实] Llumnix。https://arxiv.org/abs/2406.03243 （尾延迟数量级改善、1.5x 吞吐、36% 成本；live migration 成本）。
45. [已核实] TRACE。https://arxiv.org/abs/2609.33517 （恢复前检查准入；92.6-98.3%；98.4-99.5%；2.3x token）。
46. [已核实] GitHub Actions schedule。https://docs.github.com/en/actions/reference/events-that-trigger-workflows#schedule （高负载延迟、可能丢弃；最小 5 分钟；默认 UTC）。
47. [已核实] Airflow catchup。https://airflow.apache.org/docs/apache-airflow/stable/core-concepts/dag-run.html （每个未跑 slot 补跑）。
48. [已核实] anacron。https://man7.org/linux/man-pages/man8/anacron.8.html （错过只补一次，记录 missed）。
49. [已核实] Kleppmann fencing。https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html （fencing token；lease 依赖时钟；旧持有者写必须被拒绝）。
50. [已核实] Exactly-once 不可能性。https://bravenewgeek.com/you-cannot-have-exactly-once-delivery/ （端到端严格 exactly-once 不存在；at-least-once + 幂等/去重）。
51. [已核实] Anthropic multi-agent。https://www.anthropic.com/engineering/multi-agent-research-system （90.2%；15x token；80% 差异由 token 解释；编码任务少并行；50 subagents）。
52. [已核实] Scaling Agent Systems。https://arxiv.org/abs/2512.08296 （260 配置；+80.8% 到 -70.0%；R²=0.52）。
53. [修正] MAST 与 self-correction。https://arxiv.org/abs/2503.13657 ；https://arxiv.org/abs/2406.01297。修正点：MAST 分类法来自 150 条专家标注轨迹、1600+ LLM-judge 标注；self-correction 综述作者与结论需按修正条目使用。
54. [已核实] LLM-as-judge。https://arxiv.org/abs/2306.05685 （GPT-4 与人类约 80% 一致；位置/冗长/自我增强偏差）。
55. [已核实] Beyond Token Savings。https://arxiv.org/abs/2609.32961 （1/3 token 的配置慢 20-80%；35k 次运行）。
56. [已核实] Kiana 后台任务并发。`crates/kiana-session/src/background/mod.rs:19,61-88`（默认 8；进程级 Semaphore；所有 session/managers 共享；Queued FIFO）。
57. [已核实] Kiana Work timeout。`crates/kiana-session/src/agent_session/work_lifecycle.rs:335-370`（`sleep_until`、`apply_work_timeout`、无 queue/admission）。
58. [已核实] Kiana Work 上下文投影。`crates/kiana-session/src/work_context.rs:1-25, ...`（`kiana.work.focus`、checkpoint、无调度逻辑）。
59. [已核实] Kiana 子 agent 隔离现状。`crates/kiana-session/src/subagent/`（工作区隔离，但无 cgroup/内存/浏览器池；与 [61] 的共享工作区问题一致）。
60. [已核实] 《Kiana Work 设计想法总览》。`/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md` §1、§3、§4、§6（用户方向与历史建议分开；本文只把 §1/§4 的用户明确项当作用户要求）。
61. [已核实] 《Kiana Work 对话记录》。`/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md:530-531,1155-1170,2423,2540-2565`（后台继续、切换上下文、共享工作区/panic 残留、暂停/接管）。

## 附录：未核实与检索空白（不支撑决策）

以下条目只说明本模块没有足够证据的地方，不能作为设计依据；正文未用它们支撑任何决策。

| 空白/未核实项 | 现状 | 影响 |
|---|---|---|
| ChatGPT/Codex 定时任务的 missed/dedupe/lease 细节 | 公开文档只给产品行为，没有实现语义 | 本文只用其配额与“事件/时间互斥”，不照搬内部机制 |
| Devin/Grok 的 catch-up、重试、队列丢弃细节 | 文档未说明或只给部分 | 只借鉴 accepted/started 与速率上限 |
| Agent 工具中途抢占的代价 | 没有直接论文/实现数据；AgentRewind 未报告 checkpoint 存储/延迟 | D7 默认不在工具中途暂停、抢占默认关闭 |
| Work 级公平的实证 | 没有针对 Agent Work 的公平性论文；Autellix/Justitia 是推理场景 | D4 的参数必须靠自有评测校准 |
| ETA 预测方法 | 没有找到适用于 Agent 工作负载的可靠 ETA 模型 | 只给粗桶/Unknown |
| 跨进程/daemon 的 Work 调度 | Kiana workspace 尚无 host/daemon crate；桌面端为规划 | D14 首版单进程；P2 再扩展 |
| 非 Linux 强隔离能力 | 未在 Windows/macOS 实测 cgroup 等价物 | D8 强隔离不可用则拒绝，不降级冒充 |
| 个人助手事件风暴的真实速率 | 无运行数据 | D13 默认低速率 + 熔断，接入后校准 |
| PM 自报 urgency 的长期博弈数据 | 只有校准研究，不是调度博弈研究 | D2 限制带内 +1，运行后校准 |
| 事件与时间触发在同一 Work 上的叠加语义 | 产品文档没有明确定义 | D10 用“多个触发器 OR + lane 串行”自行定义 |
| Work 账本 v3 的最终字段 | 02 模块已规划 owner/epoch/revision，但 lane 字段尚未实现 | D15 以 `ParallelUnsupported` 显式兜底 |
| 抢占对验收率的影响 | 无数据；可能恢复后上下文/环境不一致 | 评测门槛 <20% 失效率，否则关闭 |
