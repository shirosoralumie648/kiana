# 27 通知投递与送达回执

> 本模块负责把「已经决定要让人知道」的事实可靠送达，并留下可核对的送达、已读与失败事实。
> 它不判断一件事值不值得打断，也不替人做审批决定。前者是 human-attention 的职权，后者是 approval-center 的职权。
>
> 一句话边界：**注意力模块说「要不要叫人、叫到哪一级」，本模块说「怎么叫、叫到了没有、叫了几次、用户是否已经知道」。**

## 职责与边界

### 负责什么

| 能力 | 本模块的职责 | 不包含 |
|---|---|---|
| 持久 outbox | 把「欠用户一条通知」作为事实写入与产生事件同一个 durable 事务；崩溃后可恢复 | 决定哪些事件值得入箱 |
| 渠道适配 | TUI/OSC、桌面原生通知、系统通知、邮件、IM/push 的统一适配与能力声明 | 渠道账号本身的 OAuth/连接器生命周期（connector-lifecycle） |
| 去重与合并 | 语义去重、进度合并、终局不合并、按 Work/主体限流 | 事件分级与安静时段策略（human-attention） |
| 重试与回退 | 单一重试层、错误分类、退避、渠道 park、升级阶梯执行 | 判断升级到哪一级（消费 human-attention 的 plan） |
| 送达/已读回执 | 按渠道能力给出诚实的最大回执等级；ack 水位；多端收敛 | 把「渠道接受」冒充「用户已读」 |
| 深链 | 版本化链接回 Work/Run/approval，打开时按当前权威解析；墓碑化失效目标 | 在链接里携带审批决定或绕过权限 |
| 投影与脱敏 | 按 principal、Work 可见性、渠道等级生成收件人视图；出网二次脱敏 | 许可判定本身（permissions/approval-center） |
| 失败诊断与投递审计 | 可查询的尝试记录、错误分类、哈希链审计、审计根锚定 | 把投递成功当作工作验收证据 |

### 四个不可互相替代的事实

这是本模块最重要的概念分层。把它们混在一起，就会同时出现「丢了通知」和「重复轰炸」两类事故。

| 层 | 事实 | 谁写入 | 能推出什么 | 不能推出什么 |
|---|---|---|---|---|
| L0 | 产生事件：Run 终态、审批请求、阻塞询问、失败升级 | Work ledger / approval broker / scheduler | 世界上发生了什么 | 用户是否知道 |
| L1 | 注意力决定：`AttentionRequest`，含是否打断、级别、截止、安静时段、建议渠道 | human-attention | 应不应该叫人 | 是否叫得到 |
| L2 | outbox 行：`NotificationRecord`，含 `notification_id`、收件人、主题、语义键、载荷快照、截止 | 本模块，与 L0 同事务入箱 | **我们欠用户一条通知** | 用户已经收到 |
| L3 | 渠道尝试与回执：`Accepted`、`Sent`、`Delivered`、错误分类、provider message id | 本模块 dispatcher + adapter | 渠道侧发生了什么 | 用户已经看到或理解 |
| L4 | 用户 ack / 已读水位：`Seen`、`Dismissed`、`Acted` | 用户在 Kiana 内的显式动作 | 用户已经知道/处理 | 工作本身是否正确完成 |

权威规则：

1. **L2 是投递侧唯一权威。** 没有 outbox 行，就不存在「这条通知欠着」；有了行，即使渠道全失败，它也仍然欠着，直到成功、过期或被明确取消。
2. **L3 的 `accepted` 不等于 `delivered`，`delivered` 不等于 `seen`。** 每个渠道只能声明自己能证明的最大等级（见 D3）。
3. **L4 的 ack 不等于审批决定。** ack 只表示「用户知道了」；`Approved`/`Denied` 仍由 approval broker 的 first-wins 决定。
4. **Work 永不因通知未送达而阻塞、降级或暂停。** 唯一会阻塞执行的是审批决定本身；审批的 10 分钟 TTL 不因通知失败而延长或缩短。通知失败只影响「提醒」，不影响 Work 状态机。
5. **「只送达一次」在本设计中指「同一语义事件、同一收件人、同一渠道，用户可见的最终提醒不重复」。** 网络层的 exactly-once 不可实现（R31、R44），本模块用语义幂等键、单飞尝试、渠道幂等键和 ack 水位逼近「effectively once」，并诚实记录可能的外部重复。

### 不负责什么

| 事项 | 归属模块 | 本模块的态度 |
|---|---|---|
| 一件事值不值得打断、事件分级、安静时段、注意力预算 | human-attention | 只消费其 `AttentionRequest`/`delivery_plan`；不自行重新分级 |
| 审批权限判定、参数绑定、first-wins、TTL | approval-center / approval_broker | 只投递「待审批」和「已决定」事实；不写决定 |
| 对话时间线怎么叙事、是否插入系统消息 | conversation-focus | 只提供 ack 事实和深链目标；不写时间线 |
| 通知文案的业务语义、验收措辞 | human-attention / goal-contract | 使用其给出的 `subject_label`、`decision_needed`、验收状态；不把「执行结束」写成「已验收」 |
| 渠道账号 OAuth、连接器重连、webhook 注册 | connector-lifecycle | 只消费已注册端点；连接器失效映射为 `ChannelUnavailable` |
| 数据保留期限、导出、删除 | data-lifecycle | 投递事实纳入其保留策略；墓碑保留 ID 与摘要，不保留正文 |

## 用户原始想法与扩展

### 先说清楚来源

用户的《设计想法总览》没有专门的「通知」章节。通知模块是 Work-Centric 模型的工程延伸，不是用户逐字提出的规格。下面把「用户明确说过的」「从用户方向可推出的」「调研新增的」分开，避免把工程推断伪装成用户原话。

| 来源 | 原话或方向 | 对通知模块的含义 | 性质 |
|---|---|---|---|
| 对话记录 R60:230 | 「工作完成后根据通知策略主动告知用户」 | 需要「通知策略」这一层；完成事件不能只躺在日志里 | 用户明确提到 |
| 对话记录 R60:2562 | 「只有需要用户拍板时才打断他」 | 打断必须有门槛；审批/阻塞询问才值得升级，普通进度不该弹窗 | 用户明确提到 |
| 对话记录 R60:325 | 后台任务「通知携带 workId/runId」 | 通知必须能回到具体 Work/Run，而不是一条无主消息 | 用户明确提到 |
| 对话记录 R60:1167、1179 | 现状「后台任务通知主要限于当前进程」；下一步要做「跨进程后台任务、通知、恢复和终态对账」 | 持久 outbox、重启恢复、终态对账是明确缺口 | 用户明确提到缺口 |
| 想法总览 R59:14 | 对话体验不变，内部围绕 Work 组织 | 通知是对话体验的一部分，不能变成第二个产品界面 | 用户方向 |
| 想法总览 R59:18、49 | 事实要版本化，变动只使相关事实失效，旧建议未执行前要重新审视 | 深链和通知载荷必须绑定事实版本；失效审批/验收不能打开 | 用户方向 |
| 想法总览 R59:40、50 | 不把模型说「完成」当作独立通过；提交不等于接受 | 通知措辞必须区分「执行结束」「待验收」「已验收」；投递成功不是验收 | 用户方向 |
| 想法总览 R59:48 | 显式焦点为首期要求，无焦点不默默回落全历史 | 打开通知不得静默切换 Work 焦点；必须由用户确认 | 用户方向 |
| 想法总览 R59:51 | 聚焦真实 CLI/TUI/RPC 入口和硬门禁 | 渠道适配必须落在真实入口，不能只做文档或 mock | 用户方向 |
| 模块定义与 findings | 持久 outbox、去重合并、重试回退、送达/已读、深链、审计 | 本模块的主体能力 | 调研新增（工程扩展） |
| 模块定义对 open-swe 的引用 | 「routing/channel_rules.py 决定渠道」 | **本机核对后不成立**：该文件是按 Slack 频道名规则加入频道并启动 kickoff，不是通知渠道路由；不能拿它支撑「多渠道路由」结论 | 需要修正的前提 |

### 从用户方向扩展出的三条产品要求

1. **主动告知，但不替用户决定。** 完成、失败、等待审批、阻塞询问要主动到达用户；但通知只呈现「发生了什么、需要你做什么、截止是什么」，不替用户点同意。
2. **回到工作，而不是回到消息流。** 每条可操作通知都要能回到确定的 Work/Run/审批版本；用户点开后看到的是当前权威状态，而不是通知发出时的旧快照。
3. **用户已经知道，就不再叫。** ack 是跨渠道、跨设备的收敛信号；一个端处理，其他端不再重复提醒。仅「渠道发出」不算知道。

### 调研新增、用户未提的部分

以下都是工程扩展，不能写成用户要求：持久 outbox 与 claim token、渠道能力上限、进度合并窗口、错误四分类、深链墓碑、按主体投影与出网脱敏、哈希链审计、ack 水位、端点注册表、启动摘要。文档在对应决策里给出依据与反面证据。

## 业界与开源怎么做（对比表）

### 产品、框架与系统

| 项目/机制 | 关键做法 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| deer-flow（R1、R2、R3） | 独立 `notification_deliveries` 行；claim token fencing；`(source_kind, source_key, event, provider, target)` 唯一键；入队保存 payload 快照；可重试/渠道 park/永久失败三分类；发送前重校验 | outbox 与执行状态分离、快照、唯一键、park 不消耗重试预算、stale claim 回收 | PostgreSQL/SQLAlchemy 调度器；Kiana 是单线程 LocalSet + 会话日志，不能照搬数据库轮询 |
| open-swe（R4） | app 优先、Slack 兜底；ack 最高权威；5 类永久错误；fallback 60s、桌面 8h；`UNIQUE(recipient, dedupe_key)` + `ON CONFLICT DO NOTHING` | app-first、ack 优先、永久错误不重试、兜底有时限 | fallback 发出即终态，晚到 ack 不能撤销已发 Slack；`DO NOTHING` 会静默丢掉同键新事件；固定 60s/8h 不适合多级审批 |
| Mastra core（R5、R6、R7） | 通知状态机；`dedupeKey` 与 `coalesceKey` 双键；最终报告永不合并；按 priority × thread active/idle 决定立即或摘要 | 双键、终局不合并、按活跃度决定摘要 | Kiana 没有「thread active」产品信号；不能把最终报告合并进摘要 |
| AutoGPT（R8） | 原子 claim 去重、失败释放、每用户每日上限、永久错误 DLQ、告警摘要 | 每日上限、DLQ、claim 失败释放 | 以 email 为主，没有 seen 语义；不适合逐条审批提醒 |
| OpenCode TUI（R9） | focus-aware 抑制；ANSI 清洗；长度上限 | 焦点抑制、清洗、长度上限 | 没有持久 outbox；Kiana 目前也没有可靠的 focus 信号 |
| Qwen Code / Gemini CLI（R10） | 按终端能力选择 OSC 9/99/777/BEL；非 TTY 禁用 | 能力探测、非 TTY 降级 | 没有回执；终端不支持时只是 no-op |
| Agent Zero（R11） | 应用内 inbox upsert、未读重置、版本轮询 | 应用内未读计数、版本轮询 | 没有外部渠道投递与审计 |
| A2A（R12） | push 只带 taskId，客户端再 `GetTask` 取权威状态 | 通知只做「提示」，权威状态回源 | 没有持久用户通知、ack、重试 |
| GitHub notifications（R13） | 服务端 thread `unread`/`last_read_at`；`X-Poll-Interval`；304 不耗配额 | 服务端已读水位、轮询节流 | 轮询模型；不能证明第二台设备不重复弹 |
| Slack Events API（R14） | 失败最多重试 3 次（立即/1 分钟/5 分钟）；失败率过高会暂时禁用 | 有界重试、失败熔断 | 外部平台语义；不是用户通知模型 |
| Novu Digest（R15） | 按 subscriber + grouping key 收集，窗口结束只继续一次 | 分组键、窗口合并 | 没有「终局永不合并」的保证 |
| Knock（R16、R17） | 状态分级：push/chat 永远不超过 sent；batch 窗口不可变、新 trigger 终止底层 run、渲染条数有界 | 状态上限、批量窗口、条数上限 | 托管 workflow 引擎；Kiana 不引入其运行时 |
| RFC 8030 Web Push（R18） | TTL、topic 替换旧消息、at-least-once、delivery receipt 可抑制 | TTL/过期、同主题替换、回执可选 | 只到 push service，不等于用户已读 |
| APNs（R19） | 同 `apns-collapse-id` 的请求会 merge 成一条；离线时每个 bundle 只保留一条通知 | collapse 合并、离线只留一条 | 不是「每个 collapse id 只保留最新」；静默推送受系统节流 |
| Matrix receipts / XEP-0184 / XEP-0333（R21、R22、R23） | receipt 是「截至某事件」的水位；XEP-0184 只证明到达客户端；XEP-0333 displayed 是累积语义，且明确不处理跨设备同步 | 水位语义、displayed 累积、回执只是提示 | 不能把 XEP-0184 当已读；XEP-0333 不解决多端；Matrix receipt 是 ephemeral 事件 |
| FCM / Android 通知（R24） | normal 在 Doze 下延迟；high 才尽量立即；无用户可见通知的高优先级会被降级；Android 13 新装默认无权限 | 渠道能力不可控、权限是外部状态 | 不能保证到达时间；不能绕过用户关闭 |
| Apple Mail Privacy（R25） | 隐藏 IP，发件人无法判断是否打开邮件 | 邮件 open 不能当已读 | 邮件回执不可信 |
| SQS FIFO（R26） | 5 分钟去重窗口；content-based 只哈希 body，不含 attributes | 去重窗口有界、内容哈希的边界 | 5 分钟太短；不能作为长期语义去重 |
| Slack rate limits（R27） | 每频道每秒 1 条；突发不保证存储/展示；持续超限可禁用应用 | 令牌桶、Retry-After、熔断 | 平台限制各异，不能统一假设 |
| GitHub failed webhooks（R28） | 失败不自动重投，只能手动 redeliver | 外部渠道必须自己负责重试/诊断 | 不能依赖平台兜底 |
| FCM device groups（R29） | 已弃用（2027-09-29 移除；2026-12-01 后新项目不能接入）；建议自存 token 逐端发送 | 端点注册表、逐端 fan-out | 不能依赖平台做多端去重 |
| PagerDuty escalation（R30） | 默认升级超时 30 分钟；首条规则立即；任一 responder ack 停止升级；整个 policy 最多重复 9 次 | 升级阶梯、ack 停止、时限 | 整个 policy 上限不是每规则；Kiana 审批 TTL 只有 10 分钟 |
| CoDel（R48） | 按 sojourn time 而非队列长度；TARGET 默认 5ms，INTERVAL 100ms；理想 TARGET 是 RTT 的 5–10% | 按「等待时长」老化、避免队列积压 | 网络队列算法，不能直接套通知；参数只有类比意义 |

### Kiana 现状作为对照

| 现状 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| TUI OSC 9（R52） | `Terminal::notify` 写 `ESC ] 9;title: body BEL`；清洗控制字符，无长度上限 | 终端能力探测、清洗 | 写完即返回，无法证明终端显示；无长度上限 |
| 回合结束通知（R53） | `should_notify_turn_end` 在非重试、非中止的每个回合结束都触发 | 回合结束是一个事件源 | 每个回合都弹，缺少注意力分级与合并 |
| 后台任务通知（R55） | 每会话、按 `(task_id, terminal_seq)` 最多一次；ack 在消息持久化后 | at-least-once、终态对账 | 只在当前进程/当前会话；没有跨进程 outbox；没有多渠道 |
| 审批（R50） | broker 持久化 request/decision/execution；first-wins；TTL 600s | 审批事实可订阅 | 没有主动提醒、升级、回执；等待方只能等 |
| 事件订阅（R56） | 有 durable replay/`since` 的 event feed | 可作为 RPC/桌面推送底座 | daemon 接线未完成；没有 ack 语义 |
| 配置（R54） | 只有 `notifications.enabled` | 一个总开关 | 没有渠道、重试、合并、升级、脱敏配置 |

### 对模块定义前提的修正

模块定义把 `reference_project/open-swe/openswe/routing/channel_rules.py` 描述为「决定渠道」。本机打开后，它是 Slack 频道名规则与 kickoff 任务，不是通知渠道选择器。因此：

- **不能**用它支持「多渠道路由已有成熟参考」。
- 多渠道路由在本设计中由 `DeliveryPlan` + `ChannelBinding` + 能力表实现，依据是 deer-flow 的 outbox、Knock 的状态上限、open-swe 的 app-first，而不是该文件。
- 这条修正也提醒：seed_refs 里的路径存在，不代表它承担了模块定义所说的职责；设计文档必须按实际代码语义引用。

## 研究证据（支持 / 反面）

### 支持本模块方向的证据

**持久化与事实分离**

- deer-flow 把投递行与执行状态分开，唯一键覆盖来源、事件、渠道、目标，payload 入队即快照；重放执行结果不会产生第二条投递（R1）。这直接支持 L2 作为独立权威层。
- deer-flow 对可重试、渠道不可用、永久失败分别处理；渠道 park 不消耗单条通知的重试预算，stale claim 可回收（R2）。这支持「渠道故障不应让每条通知各自耗尽预算」。
- deer-flow 发送前重新校验目标连接、用户偏好、人工输入是否仍待处理（R3）。这支持「快照内容不变，但可操作事件发送前要重校验」。
- open-swe 以 app 为第一渠道、Slack 为兜底，ack 是最高权威，且把凭据失效、用户禁用、渠道不存在等列为永久错误（R4）。这支持 ack 分层与错误分类。
- Mastra 的最终报告永不 coalesce，并用持久通知做「恰好一条」兜底（R6）。这支持「终局不可合并」。
- Sagas 的补偿语义说明：部分执行需要显式补偿，不能假装没发生（R37）。通知侧的对应物是「已发出的外部消息不能撤回，只能发更正/墓碑」，不能把未 ack 当成未发生。
- End-to-End 论证指出，端到端可靠性不能由底层逐跳确认替代（R31）。通知的「用户知道」只能在端上确认，渠道 accepted 只是底层机制。
- 「exactly-once 不可实现，只能靠幂等与去重伪装」是分布式系统的共识（R44）。本模块因此不承诺网络层恰好一次，只承诺语义去重与 ack 收敛。

**去重、合并与限流**

- Mastra 用 `dedupeKey` 与 `coalesceKey` 双键：前者防重复事件，后者把同一主题的连续事件收进摘要（R5）。这支持双键设计。
- AutoGPT 用原子 claim 去重、失败释放、每用户每日上限（R8）。这支持「先占坑再发送」和每日上限。
- Novu Digest 按 subscriber + grouping key 收集，窗口结束只继续一次（R15）；Knock batch 窗口不可变、新 trigger 终止底层 run、渲染条数有界（R17）。这支持「固定有界窗口」和「新版本终止旧批次」。
- GitHub 的服务端 thread 已读状态与 `X-Poll-Interval` 说明，已读水位应由服务端持有，客户端轮询要节流（R13）。
- Slack 的失败重试有界（3 次）且失败率过高会熔断（R14）；Slack Web API 有每频道每秒 1 条的限制，突发不保证展示（R27）。这支持「重试有界 + 渠道令牌桶 + 熔断」。

**回执与已读**

- Knock 明确 push/chat 的状态永远不会超过 `sent`（R16）。这支持「按渠道声明最大回执等级」。
- Matrix receipt 是「截至某事件」的水位，`m.read.private` 清通知且不发给其他用户；同一用户取更靠前的 receipt（R21）。这支持「水位 + 私有已读 + 通知计数」。
- XEP-0184 的 `<received>` 只证明到达收件人控制的客户端，不证明已读或理解，且可能收到多个 ack（R22）。这支持「delivery receipt 不是 read receipt」。
- XEP-0333 的 displayed 是累积语义，多条同时显示时只对最新一条发送（R23）。这支持「displayed 水位」而不是逐条布尔值。

**升级、注意力与失败模式**

- PagerDuty 的 escalation policy 有超时、重复上限、任一 responder ack 后停止（R30）。这支持「阶梯 + ack 取消 + 总时限」。
- 临床警报的 override 率 49%–96%，高层级药物过量警报仍有 27% 被 override（R33）；DDI 警报 top 50 对的平均 override 率在 95.1%–99.3% 之间（R34）。这说明「发得越多不等于越有效」，支持「少而准 + 升级有上限」。
- Iqbal 的现场研究：每小时 email 4.28 个、IM 3.21 个、总体 3.74 个；IM 立即响应 71.01%，email 延迟响应 59.2%、平均 7 分 32 秒；返回原应用 email 9 分 33 秒、IM 8 分；27% 的 suspension 超过 2 小时（R35）。这支持「不同渠道的响应行为不同，审批提醒应优先即时渠道，邮件只作兜底」。
- Mark 的研究：被打断的任务更快（20.31/20.60 分钟 vs 基线 22.77 分钟），质量无显著差异，但压力、挫败、时间压力、努力显著更高（R36）。这支持「打断有认知成本，不能把每个回合结束都当通知」。

**深链、版本与审计**

- Memento 用 URI-R/URI-G/URI-M/URI-B 与时间协商，把「旧版本」变成可寻址对象（R38）。这支持「深链要绑定事实版本与时间」。
- Scholarly Context 发现 20% 的 STM 文章存在 reference rot，含 web 引用的文章中约 7/10 受影响；在最宽 delta 下 Elsevier 与 PMC 约 25% 的 URI 有代表性 Memento（R39）。这支持「链接会腐烂，必须有墓碑和当前权威解析」。
- Perma 研究法律引用的链接腐烂：SCOTUS 49.9%、HLR 26.8%、HRJ 29.9%、JOLT 34.2%；在 SCOTUS 语料中，353 条返回 200 的链接里 76% 仍含被引材料（R40）。这支持「200 不等于内容仍正确」。
- Confused Deputy 说明，有宽泛权限的组件被调用者诱导去操作其无权操作的对象（R41）。这支持「深链不能携带环境权限，必须按查看者身份重新鉴权」。
- Myers–Liskov 的信息流标签要求 declassification 有有效权限且由数据 owner 本地决定（R42）。这支持「按收件人投影 + 显式降密」。
- Certificate Transparency 的 Merkle 哈希链、审计路径和一致性证明（R43）支持「投递审计可被第三方验证，而不只是应用日志」。

### 反面证据与必须承认的限制

- **TUI/OSC 和桌面 toast 没有回执。** Kiana 的 `format_terminal_notification` 只保证字节写入，不能证明终端显示；终端可能不支持 OSC 9，也可能被 multiplexer 吞掉（R52）。因此 TUI 渠道最多只能到 `Accepted`。
- **APNs 的 collapse 不是「每个 id 保留最新」。** 同一 collapse id 会 merge 成一条；离线时每个 bundle 只保留一条通知，短时间多条时不保证是最新（R19）。不能把它当多事件队列。
- **邮件 open 不可信。** Apple Mail Privacy Protection 隐藏 IP，发件人无法判断是否打开（R25）。邮件 open 不能升级为 `Seen`。
- **XEP-0333 明确不处理跨设备 displayed 同步**（R23）；Matrix receipt 是 ephemeral 事件，服务端虽有 per-room 映射，但不承诺跨设备一致（R21、R29）。多端收敛必须自建。
- **FCM device groups 已弃用**，新项目不能接入，平台不提供多端去重原语（R29）。必须自存端点。
- **外部渠道的失败语义不可控。** Slack 突发消息可能不存储/不展示，持续超限可禁用应用（R27）；GitHub 失败 webhook 不自动重投（R28）。不能假设「调用成功」等于「用户看到」。
- **重试会放大故障。** Metastable failures 中 retry 是超过 50% 事故的维持效应，事故常见持续 4–10 小时（35%）（R32）；AWS 的五层重试、每层三次可把数据库负载放大 243 倍（R47）。必须有抖动、预算、熔断和单层重试。
- **SQS FIFO 的去重窗口只有 5 分钟，content-based 只哈希 body 不含 attributes**（R26）。不能把平台去重当长期语义去重。
- **临床警报的 override 率极高**（R33、R34），CDS 建议的依从性也有限；「多提醒」不是「更安全」。
- **用户会离开。** Iqbal 的研究中 27% 的 suspension 超过 2 小时，email 平均 7 分 32 秒才响应（R35）；审批 TTL 只有 10 分钟（R50），外部邮件兜底很可能在用户看到前就过期。
- **链接会腐烂，旧链接可能仍返回 200 但内容已变**（R39、R40）。深链必须在打开时解析到当前权威，而不是相信 URL 里的旧参数。
- **Kiana 现状没有通用 outbox。** 后台任务通知只覆盖当前进程/当前会话的终态（R55）；回合结束通知每个回合都触发（R53）；审批没有主动提醒（R50）；event feed 没有 daemon 接线（R56）。这是本模块要补的差距，不是已有能力。
- **没有针对编码 Agent / Work 审批通知的实证研究。** 用户看到审批后多久决策、合适的合并窗口、通知失败后是否继续工作，均无直接数据；现有结论来自人类中断研究、临床警报和消息协议类比（见未核实项 U1–U3）。因此本模块的默认参数是「可配置的判断」，不是「已被证实的真理」。

### 证据如何改变设计

| 证据 | 设计响应 |
|---|---|
| 渠道回执能力差异（R16、R19、R25、R52） | D3 按渠道声明最大等级；TUI/邮件最高 `Accepted`；push/IM 最高 `Sent`；只有显式动作才是 `Seen` |
| exactly-once 不可实现（R31、R44）、SQS 窗口短（R26） | D4/D5 语义幂等 + 单飞 + 渠道幂等键 + ack 水位；承认外部可能重复 |
| retry 放大（R32、R47） | D4 单层重试、全抖动、四类错误、park、熔断、预算 |
| 警报疲劳（R33、R34） | D5 终局不合并但进度合并；D6 最多 3 级、ack 即停、TTL 即停 |
| 多端无平台原语（R21、R23、R29） | D9 自建 per-principal 水位 + 端点注册表 |
| 链接腐烂（R38、R39、R40） | D7 版本化深链 + 打开时解析 + 墓碑 |
| 权限混淆（R41、R42） | D8 按收件人投影；D7 查看能力只读、绑定查看者 |
| 审批 TTL 600s（R50） | D6 审批阶梯 0/60/180/300s，600s 停止；不无限重试 |
| 无实证数据（U1–U3） | 参数全部可配置；验证以确定性不变量为主，生产指标只做观察与回归 |

## 设计决策（D1, D2...）

### D1 权威分层与「Work 不因通知失败而阻塞」

**决策**

1. 采用 L0–L4 五层事实（见「四个不可互相替代的事实」）。`NotificationRecord` 是投递侧唯一权威；渠道回执与用户 ack 是同一行上的后续事实，不能互相替代。
2. `Accepted`、`Sent`、`Delivered`、`Seen` 是不同等级；`Seen` 只由用户在 Kiana 内的显式动作产生。渠道的 read/open 回执只作为提示，不升级为 `Seen`。
3. Work、Run、审批等待都不因通知未送达而阻塞、降级或暂停。审批等待只受 approval broker 的 TTL 和 first-wins 约束；通知失败不改变 TTL，也不改变决定。
4. 通知失败只写投递事实和诊断，不写 Work 状态；Work 状态的唯一权威仍是 Work header（R51）。
5. 「送达」在 UI 上必须带限定词：TUI 显示「已发出（终端不保证显示）」，邮件显示「已交给邮件服务」，push/IM 显示「已发送」，只有用户 ack 显示「已读/已处理」。

**理由**

通知是「提醒」，不是「执行的前置条件」。把 Work 绑在通知 ack 上，会让渠道故障变成工作故障，也会把「用户没看手机」误判为「工作不能继续」。反过来，把 `accepted` 当 `delivered` 会让用户以为已经知道，实际从未看到。分层是唯一能同时避免「丢通知」和「假已读」的结构。

**依据**：R1（outbox 与执行状态分离）、R4（ack 是最高权威）、R21（receipt 水位）、R31（端到端）、R44（exactly-once 不可实现）、R50（审批 TTL/first-wins）、R51（Work header 权威）。

**反面证据与应对**

- 反面：open-swe 在 fallback 发出后把状态当终态，晚到 ack 无法撤销已发 Slack（R4）。应对：本设计把「已发出」与「用户 ack」分开；晚到 ack 只更新水位并停止后续提醒，不假装撤回已发消息；如需更正，发一条明确的更正通知。
- 反面：用户可能把「已发送」理解成「已读」。应对：UI 文案分级；不提供模糊的「已送达」；对外部渠道只显示「已交给渠道」。
- 反面：Work 继续可能导致用户在未读通知的情况下错过审批，审批过期后 Run 失败。应对：这是审批 TTL 的产品语义，不是通知模块能修的；D6 在 TTL 内做有限升级，过期后由 approval-center 记录 `Expired`，Work 按既定状态机处理；通知模块不延长 TTL。

**被否决的备选**

- 「ack 才继续执行」：把渠道可用性变成工作可用性，且与审批 first-wins/TTL 冲突。
- 「渠道 accepted 即视为已读」：与 Knock、XEP-0184、Apple Mail 的证据冲突。
- 「不做 outbox，直接调用渠道」：崩溃即丢，重试即重复，无法审计。
- 「通知失败时自动降级 Work」：越权，且会让用户误以为工作失败是通知失败导致的。

### D2 同事务入箱、确定性 ID 与载荷快照

**决策**

1. **同事务入箱。** 产生事件的 durable 提交与 outbox 行写入在同一个 `Transaction` 中：Run 终态在 finish/commit 时 stage；审批请求在 `approval.request` 持久化时 stage；后台任务终态在其 journal 记录持久化时 stage。提交失败则事件与通知都不存在；提交成功则通知一定欠着。
2. **确定性 ID。** `notification_id = SHA-256(canonical_json(semantic_key))`，`semantic_key` 至少包含 `recipient_principal`、`subject_kind`、`work_uid`、`run_id`、`event_kind`、`fact_version`。不使用随机 UUID 作为主键；同一语义事件重放得到同一 ID。
3. **载荷快照。** 入箱时保存渲染后的收件人投影（标题、一行摘要、需要什么决定、风险、截止、链接参数、`fact_version`、`as_of_seq`、审批 `args_digest`/`policy_version`、投影级别、渲染器版本、正文摘要）。发送时不再读实时 Work 重渲染。
4. **发送时重校验。** 快照内容不变，但可操作事件（审批、询问、需要决定）在每次尝试前重校验：审批仍未决定、`args_digest`/`policy_version` 未变、TTL 未过、Work/Run 仍存在且可见；进度/终局事件重校验是否已被更新版本 supersede 或目标已墓碑。重校验失败则转 `Superseded`/`Expired`，不发送旧内容。
5. **事实版本。** Work 事件用 `LedgerSeq` 作为 `fact_version`；审批用 `args_digest`（并附 `policy_version`）；验收/证据事件用其 `verification_id` + 版本。版本进入 ID、载荷和深链，保证「同一事件的不同版本」不会被唯一键静默吞掉。

**理由**

崩溃点最容易丢通知：事件已持久化、通知还没写，重启后就没人知道欠着。同事务是唯一能保证「有事件必有 outbox」的方式。确定性 ID 让重放、重试、跨进程恢复都幂等；载荷快照防止重试时 Work 已变化导致内容漂移；发送时重校验防止把已撤销的审批又弹出来。

**依据**：R1（payload 快照、唯一键）、R3（发送前重校验）、R4（永久错误与 fallback）、R50（审批绑定字段）、R51（Work 状态）、R55（后台 journal 的 at-least-once/ack 模式）、R59:18/49（事实版本化）。

**反面证据与应对**

- 反面：open-swe 的 `UNIQUE(recipient, dedupe_key)` + `ON CONFLICT DO NOTHING` 会静默丢掉同键的新事件（R4）。应对：语义键包含 `fact_version`；新版本是新行；旧 pending 行显式 `Superseded`，附 `superseded_by`，不静默丢。
- 反面：快照会过时，用户点开看到旧审批。应对：快照只用于「通知文案」，操作必须回源；D7 的深链打开时解析当前权威；发送前重校验。
- 反面：同事务写入增加提交体积，可能影响主路径延迟。应对：outbox 行只存投影与摘要，不存原始证据；单行有界；写入与事件同批，不额外 fsync；用 failpoint 测试确认崩溃语义。
- 反面：确定性 ID 可能因 canonical JSON 实现差异而不稳定。应对：只用 `kiana-json::stringify` 产出规范字节；固定键序、数字格式；对 ID 计算做黄金测试（golden test）。

**被否决的备选**

- 随机 UUID + 「插入前查重」：重放会产生第二个 ID，查重有竞态。
- 先提交事件、再异步补 outbox：崩溃窗口丢通知；补偿任务复杂且不可证。
- 发送时实时读 Work 渲染：重试内容漂移，且会把「发送时的新状态」冒充「事件时的状态」。
- 把原始 Work 快照整个塞进 outbox：体积、隐私、保留期都不可控。

### D3 状态机、渠道能力上限与「诚实的回执」

**决策**

1. **outbox 行状态**：`Pending`（待发送）、`Inflight`（有 claim token 的尝试中）、`Accepted`（渠道已接受，达到该渠道最大可证等级）、`Failed`（永久失败或重试耗尽）、`Superseded`（被更新版本取代）、`Expired`（超过 `notify_expires_at`）。`Seen`/`Dismissed` 不是行状态，而是 ack 水位上的事实，避免把「用户已读」与「投递成功」混成一个状态机。
2. **尝试状态**：每次尝试单独记录 `Pending`/`Inflight`/`Accepted`/`Failed`，含渠道、端点、时间、错误分类、provider message id、请求摘要、响应摘要。
3. **渠道能力表**（v1）：

| 渠道 | 可证明的最大等级 | 说明 |
|---|---|---|
| TUI/OSC | `Accepted` | 写入成功；终端是否显示不可证 |
| 系统通知/桌面 toast | `Accepted` | OS API 接受；是否展示不可证 |
| 邮件 | `Accepted` | SMTP/API 接受；open 不可信；DSN bounce 单独记录 |
| Push（APNs/FCM） | `Sent` | 交给 push service；collapse/节流/权限不可控 |
| IM（Slack/Matrix 等） | `Sent` | API 接受；已读回执只作提示，不升级 `Seen` |
| 应用内通知面板 | `Seen` | 只有用户在 Kiana 内显式打开/标记/处理才记 `Seen` |

4. **`Delivered` 在 v1 不使用。** 没有渠道能稳定证明「到达用户设备且用户可见」；保留枚举值但不产生，避免未来语义漂移。若未来某渠道提供可验证的设备级 delivery，再按能力表开启。
5. **`Seen` 只由 ack 水位派生。** 单条通知的 `Seen` 是「用户 ack 的 `ledger_seq` ≥ 该通知的 `fact_seq`」；不是某个渠道的布尔值。邮件 open、Matrix read receipt、IM 蓝勾都只存为 `ReceiptHint`，不参与 `Seen` 判定。
6. **失败不是行状态。** 永久失败进 `Failed`；可重试失败留在 `Pending` 并带 `next_attempt_at`；渠道不可用进 `Pending` 的 park 子状态（用 `parked_until` 表达），不消耗单条重试预算。

**理由**

渠道能力不同，统一说「已送达」必然撒谎。Knock 也只让 push/chat 到 `sent`（R16）；XEP-0184 只证明客户端收到（R22）；Apple Mail 无法判断打开（R25）；Kiana 的 OSC 9 只保证写入（R52）。把 `Seen` 从行状态中拿出来，放到 per-principal 水位，才能同时支持多端收敛和「一条通知在多个渠道上的不同回执」。

**依据**：R16、R21、R22、R23、R25、R29、R52、R53。

**反面证据与应对**

- 反面：用户想要「已读」的确定感，但 TUI 给不了。应对：UI 明确写「已发出」；真正的「已读」只在应用内动作后出现；把「打开深链」视为显式动作（用户确实看到了目标），但仍需登录/鉴权。
- 反面：IM 的已读回执可能被用户关闭。应对：不依赖；只作提示。
- 反面：`Delivered` 永远不用会让状态机看起来缺一级。应对：在文档和代码注释里说明「保留但不产生」；能力表驱动，未来可开。
- 反面：把 `Seen` 放水位会让「某条通知是否已读」需要 join。应对：提供 `is_seen(notification_id)` 的派生函数和索引；UI 只查投影。

**被否决的备选**

- 单一 `delivered` 布尔：无法表达渠道差异，必然误导。
- 每个渠道各自维护 `read` 布尔：多端冲突，无法收敛。
- 把 `Seen` 写成 outbox 行状态：一次 ack 要改多行，且与「投递状态」耦合。
- 邮件 open 算 `Seen`：与 Apple Mail Privacy 证据冲突。

### D4 单一重试层、四类错误、全抖动与发送权租约

**决策**

1. **只有一个重试层：`kiana-notify` 的 dispatcher。** 渠道 adapter 不做重试；adapter 只做一次尝试并把结果/错误原样返回。这样不会出现「adapter 重试 × dispatcher 重试」的乘法放大。
2. **错误四分类**：
   - `Retryable`：超时、连接重置、5xx、408/425、临时 DNS 失败。消耗 `retry_attempts`，按退避重试。
   - `Throttled`：429/限流，带 `retry_after_ms`。不消耗普通预算，按 `Retry-After` 或渠道桶排队。
   - `ChannelUnavailable`：adapter 未安装/未运行、端点被禁用、凭据刷新中、无 TTY、daemon 不在线、渠道被删除。进入 park：`parked_until` 固定 15 分钟起，按次数退避，最多 24 小时或 96 次；不消耗单条通知的 `max_attempts`。
   - `Permanent`：401/403 凭据无效、404 目标不存在、410 已删除、用户被禁用/拉黑、payload 被渠道拒绝且不可修复。直接 `Failed`，写诊断，不重试。
   - 另有 `Cancelled`（ack/supersede/expiry/shutdown）和 `Success`，不是错误分类。
3. **退避**：`delay = min(cap, base * 2^(attempt-1))`，`base=1s`，`cap=5min`；实际等待 `uniform(0, delay)`（full jitter），抖动种子由 `hash(notification_id, attempt, dispatcher_epoch)` 生成，保证测试可复现。`Throttled` 优先用 `Retry-After`，并受渠道令牌桶约束。`max_attempts=8`（可配置）；超过后 `Failed`。
4. **单飞与租约**：`claim_token` 为 32 字节随机数的十六进制（64 字符），`claim_expires_at = now + 60s`；dispatcher 在处理期间续租；写完结果必须持有仍有效的 token。启动或定时扫描回收 `Inflight` 且租约过期的行，回收后重新 `Pending`。同一 `(notification_id, endpoint_id)` 同时最多一个 `Inflight`。
5. **渠道级熔断与令牌桶**：每个渠道维护连续失败计数和半开探测；失败率超过阈值时暂停该渠道的新尝试，转入 park，避免拖垮其他渠道。每渠道令牌桶按平台限制配置（如 Slack 每频道每秒 1 条，R27；邮件按 SMTP/API 配额）。
6. **渠道幂等键**：adapter 尽量传 provider 幂等键（邮件 `Message-ID`、IM `client_msg_id`/`idempotency_key`、push `collapse_id`/`apns-collapse-id`）；没有幂等键的渠道，在正文/页脚带稳定 `notification_id`，并在应用内按 ID 去重。**不承诺外部零重复**；审计记录重复尝试。

**理由**

重试是故障放大器：AWS 的五层、每层三次重试可把数据库负载放大 243 倍（R47）；retry 是超过 50% 事故的维持效应（R32）。单层重试 + 抖动 + 有界预算 + 渠道熔断是唯一可控的结构。渠道 park 与单条预算分离，避免「渠道整体挂了，每条通知各自烧完 8 次」。租约与 claim token 防止多 dispatcher/重启导致双发。

**依据**：R2（park、stale claim）、R14（有界重试/失败熔断）、R18（TTL/at-least-once）、R26（去重窗口有限）、R27（速率限制）、R32（metastable）、R46（full jitter）、R47（重试放大）、R52（adapter 只写一次）、R55（at-least-once 与 ack）。

**反面证据与应对**

- 反面：full jitter 可能让高优先级审批延迟到不可接受。应对：审批/询问的首次尝试不抖动，立即发；抖动只用于重试；`Immediate` 级别有独立的短预算。
- 反面：park 24 小时可能让通知在审批 TTL 后才发现渠道恢复。应对：审批类通知有 `notify_expires_at`，过期转 `Expired`，恢复后不补发；只发一条「已过期」摘要。
- 反面：provider 幂等键不一定被支持。应对：能力表标注 `idempotency: Strong|Weak|None`；弱/无幂等的渠道接受可能重复，用正文 ID 和应用内去重兜底；审计可见。
- 反面：租约 60 秒对慢邮件/IM API 不够。应对：续租；adapter 调用有超时（建议 30s），超过则取消并回收；慢渠道单独 worker 预算。
- 反面：渠道熔断会掩盖「只有某个收件人失败」。应对：熔断按渠道 + 端点健康度；单收件人永久错误仍单独 `Failed`；诊断区分。

**被否决的备选**

- 每个 adapter 自己重试：乘法放大，无法统一预算。
- 无限重试/固定间隔：重试风暴，且审批 TTL 后无意义。
- 渠道不可用也消耗 `max_attempts`：渠道故障会让所有通知一起失败。
- 只靠 provider 去重：SQS 窗口 5 分钟（R26），不能覆盖长重试。
- 用随机 UUID 做 claim：无法复现测试；claim 只需不可预测，用 CSPRNG 即可。

### D5 双键去重/合并、终局不可合并与有界窗口

**决策**

1. **两个键，职责不同**：
   - `dedupe_key`：语义事件身份，等于 D2 的 `semantic_key` 的规范哈希。同一 `dedupe_key` 只允许一行；重放返回已有行，不新建。
   - `coalesce_key`：可合并主题，至少包含 `(recipient_principal, work_uid, attention_class, subject_key)`。只有 `Progress` 类通知参与合并；`Final`、`DecisionRequired`、`Reminder`、`Digest`、`Failure` 永不合并。
2. **终局与审批永不合并**：Run 完成/失败、验收结果、审批请求、审批决定、阻塞询问各自独立成行。宁可多一条，不可把「需要你决定」合并进「进展摘要」。
3. **固定有界窗口**：进度合并窗口从**该主题第一条事件**开始计时，不被后续事件延长。活跃窗口默认 30 秒，空闲窗口默认 5 分钟；窗口内最多 20 条事件；窗口结束发一条摘要（含计数、最早/最新版本、是否需要动作）。窗口参数可配置，但有硬上限（如 5 分钟/20 条），防止无限延长。
4. **新版本显式取代，不静默丢弃**：同一 `coalesce_key` 下，如果新事件带来更高的 `fact_version` 且旧 pending 行尚未发送，旧行转 `Superseded`，`superseded_by` 指向新行；新行继承未过期的截止。不是 `ON CONFLICT DO NOTHING`。
5. **首次失败立即发**：`Progress` 中如果 `event_kind=Failure` 或 `attention_class=Immediate`，不参与合并，立即发；只有重复的、非终局的进展才合并。
6. **跨 Work 风暴抑制**：每 principal 每日主动通知上限默认 50 条（终局、审批、失败豁免）；每 Work 每 30 秒最多 1 条非终局通知；每渠道令牌桶；超出上限的进度通知不丢弃事实，只转成一条「有 N 条进展未推送」的摘要（最多每天 1 条）。
7. **顺序**：合并摘要按 `ledger_seq` 排序，不按墙钟；同一 Work 的终局必须晚于其进度摘要；如果终局在窗口内到达，窗口立即关闭，先发终局，不再发同主题摘要。

**理由**

没有双键，要么重复（同一事件多渠道/多重试），要么漏新事件（唯一键 DO NOTHING）。没有终局豁免，用户会在摘要里错过「需要审批」。没有固定窗口，合并会无限延迟。没有上限，多个 Work 同时跑会形成风暴。

**依据**：R5（双键）、R6（最终报告不合并）、R8（每日上限、claim 释放）、R14（有界重试）、R15（digest 窗口）、R16/R17（batch 窗口不可变、条数有界）、R4（DO NOTHING 丢新事件）、R50（审批独立）。

**反面证据与应对**

- 反面：合并会延迟首次反馈，用户觉得「没反应」。应对：`Immediate`/审批/失败立即发；进度合并只用于重复进展；窗口首条事件到达时先发一个「已收到，稍后汇总」的轻量提示（可选，默认关闭，避免更多噪声）。
- 反面：固定窗口可能在窗口结束前又来了终局，导致摘要与终局重复。应对：终局到达即关闭窗口，取消待发摘要；若摘要已发出，终局明确写「更新」，不重复旧内容。
- 反面：每日 50 条上限可能挡住重要终局。应对：终局/审批/失败豁免；上限只作用于 progress/reminder；超出时写审计和一条摘要，不丢事实。
- 反面：`coalesce_key` 粒度太粗会把不同 Run 的进展混在一起。应对：`subject_key` 含 `run_id`；跨 Run 只在 `work_uid` 级别做「有 N 个 Run 完成」的摘要，不合并内容。

**被否决的备选**

- 单一 `dedupe_key` 既去重又合并：无法区分「重复」与「新版本」。
- 全局一个 coalesce 窗口：会把不相关 Work 混在一起。
- 窗口随新事件延长：饥饿，且审批可能永远等不到摘要。
- 唯一键 + `DO NOTHING`：静默丢新事件（R4）。
- 每渠道各自合并：跨渠道无法保证「只打扰一次」。

### D6 升级阶梯：执行注意力计划，不重新分级

**决策**

1. **notify 不判断重要性。** 升级阶梯来自 human-attention 的 `DeliveryPlan`；如果计划缺失，使用下面的默认表，但默认表只是 fallback，不是第二套分级器。
2. **默认阶梯（可配置）**：

| 事件 | 第 1 级 | 第 2 级 | 第 3 级 | 停止 |
|---|---|---|---|---|
| 审批/需要决定（TTL 600s） | 应用内 0s | 系统/桌面 60s | IM/邮件 180s | 300s 未 ack 再提醒一次；600s 过期即停 |
| 阻塞询问（无硬 TTL） | 应用内 0s | 系统 5min | IM/邮件 15min | 用户 ack 或问题关闭；最多 3 级 |
| 后台完成 | 应用内 0s | 系统 30s | 摘要 15min | 用户 ack/打开；不默认发邮件/IM |
| 失败升级 | 应用内 0s | 系统 0s | 仅当 attention=Immediate 才 IM/邮件 | ack 或过期；最多 3 级 |

3. **首级永远是应用内。** 外部渠道只在配置启用且 attention 允许时使用；没有配置邮件/IM 就只做应用内 + 系统。
4. **渠道失败是回退，不是升级。** 第 2 级渠道不可用 → 尝试同级的下一个可用渠道；仍失败 → 进入下一级或 park；不重复同一渠道。
5. **ack 取消所有未执行级别。** 用户 ack、审批决定、问题关闭、通知 supersede/expiry 都取消后续级别；已发出的外部消息不撤回，只停止后续提醒。
6. **最多 3 级，总时长不超过通知的 `notify_expires_at`。** 审批类不得超过 600s；询问/后台按其截止；没有截止的默认 24 小时。
7. **安静时段**：human-attention 给出 quiet hours；notify 在安静时段只做应用内，不做系统/外部；除非 attention 明确 `override_quiet=true`（如安全失败）。安静时段不阻塞 ack 的接收。

**理由**

升级不是「越多越好」。PagerDuty 的 9 次重复是整个 policy 的上限（R30），临床警报的高 override 率（R33、R34）说明重复会让人麻木。审批 TTL 只有 10 分钟（R50），所以邮件/IM 必须在 180s 左右发出，否则用户看到时已经过期。后台完成不需要邮件，摘要在 15min 足够。

**依据**：R30（升级/ack/时限）、R33/R34（警报疲劳）、R35（渠道响应差异）、R4（fallback 终态问题）、R50（TTL）、R60:2562（只有需要拍板才打断）。

**反面证据与应对**

- 反面：用户可能整天不看 TUI，只收邮件；180s 才发邮件太晚。应对：配置可把审批的邮件级提前到 30s；或用户把邮件设为第 1 级（但仍是「应用内 + 邮件」并行，不是替代）；默认值按「先轻后重」。
- 反面：邮件延迟不可控，可能在 TTL 后才到。应对：邮件正文带「此审批可能已过期，点击查看当前状态」；深链解析会显示 `Expired`；不补发过期审批。
- 反面：ack 取消所有级别，但用户只是点开看了一眼，没做决定。应对：`Seen` 与 `Acted` 分开；看到审批不等于决定；审批的后续提醒在 `Seen` 后是否停止由 attention 的 plan 决定；默认 `Seen` 停止重复提醒，但不停止 TTL 倒计时。
- 反面：安静时段可能挡住安全失败。应对：仅 `attention.override_quiet=true` 的安全失败可穿透；穿透写入审计。

**被否决的备选**

- notify 自己按事件类型分级：与 human-attention 冲突，双权威。
- 所有渠道同时发：重复轰炸，且无法归因。
- 无限重复直到 ack：PagerDuty 的证据不支持；审批 TTL 也不允许。
- 审批只发应用内：用户离开 TUI 就错过；与「主动告知」冲突。

### D7 版本化深链、打开时解析与墓碑

**决策**

1. **链接格式**（应用内）：
   `kiana://w/{work_uid}/r/{run_id}?n={notification_id}&a={approval_id}&v={fact_version}&as_of={ledger_seq}`
   外部 HTTPS 使用 `https://<host>/n/{notification_id}?v={fact_version}&as_of={ledger_seq}`，可附只读能力 `cap`。
2. **链接只带定位，不带决定。** 禁止 `decision=approve`、`approve_token`、`args_digest` 作为可执行凭证。`approval_id` 只用于定位；是否可批准由打开后的鉴权 + 当前审批状态决定。
3. **打开时解析当前权威。** 服务端/应用用 `work_uid`、`run_id`、`approval_id` 读 Work ledger / approval broker 的当前状态，返回：
   - `Valid`：目标仍存在、版本匹配、审批仍待处理、TTL 未过、查看者有权限。
   - `Superseded { current }`：有更新版本；显示当前版本，并把旧链接标为「已被取代」，不提供旧审批的批准按钮。
   - `Expired`：审批过期或通知过期；显示「已过期」，不提供批准。
   - `Forbidden`：查看者无权查看该 Work/审批；不泄露标题、内容、是否存在。
   - `NotFound`：目标不存在；墓碑。
4. **墓碑条件**：通知被 supersede；审批已决定/过期；`args_digest` 或 `policy_version` 不匹配；Work/Run 被删除或不可见；通知超过 `notify_expires_at`。墓碑保留 `notification_id`、`work_uid`、`reason`、`at_seq` 的摘要，不保留正文。
5. **外部只读能力**：`cap` 是签名的只读能力，绑定 `(notification_id, viewer_principal, scope=view, exp≤10min)`；转发给他人后因 viewer 不匹配而 `Forbidden`。`cap` 不是审批能力，不能 approve/deny。外部链接首次打开要求登录；未登录只显示「请登录查看」。
6. **审批动作只在应用内。** 外部链接打开后跳到应用内审批面板；用户必须显式点击「同意/拒绝」，并经过 approval-center 的鉴权与参数绑定。禁止 GET 侧效应；一次性 nonce 防重放；应用间跳转用 PKCE/App Links，避免自定义 scheme 被劫持（R45、R49）。
7. **不静默切换焦点。** 打开链接可以预选 Work，但不自动把当前会话焦点切过去；用户确认「切换」后才调用 `work_context` 的显式 focus。后台通知永不改焦点（R57、R59:48）。
8. **深链与通知版本绑定**：`v` 与 `as_of` 只用于判断「通知讲的是哪一版」；打开后显示的是当前版。若当前版与通知版不同，页面顶部显示「通知发出后已有更新」，并列出变更摘要（来自 Work ledger），不把旧结论当当前结论。

**理由**

深链最容易犯两个错：链接带审批决定（被转发即越权），或链接指向旧快照（用户批准了已被取代的审批）。A2A 的做法是只带 taskId，客户端再 `GetTask`（R12），这是正确的方向。Memento 说明旧版本必须可寻址且要与当前版本区分（R38）；reference rot 说明链接会腐烂，必须有墓碑（R39、R40）。Confused Deputy 说明不能把应用的宽权限借给链接调用者（R41）。

**依据**：R12、R38、R39、R40、R41、R42、R45、R49、R50、R57、R59:18/48/49。

**反面证据与应对**

- 反面：Memento 的 25% 代表性覆盖只适用于 Elsevier/PMC 最宽 delta，不是所有链接都能找到旧版（R39）；Perma 的 76% 只适用于 SCOTUS 的 353 条 200 链接（R40）。应对：不假设旧版总是可恢复；墓碑只保证「不会误用旧版」，不保证「总能展示旧版」。
- 反面：200 状态可能内容已变（R40）。应对：打开时用 `fact_version` + 当前 ledger 比对，不只看 HTTP 200。
- 反面：外部邮件链接被转发。应对：`cap` 绑定 viewer；未登录先登录；`Forbidden` 不泄露存在性。
- 反面：用户嫌登录麻烦，希望一键批准。应对：审批是高风险动作，必须登录 + 显式点击；这是安全取舍，不接受「邮件里点一下就批准」。
- 反面：Android App Links 验证失败会落到浏览器（R49）。应对：HTTPS 链接始终可用；应用内链接用 `kiana://`，外部用 HTTPS；验证失败时降级为「在应用内打开」的提示。
- 反面：深链打开会自动改焦点，违背显式焦点。应对：只预选，不切换；确认后才 focus。

**被否决的备选**

- 链接携带 `approve_token`：转发即越权，违反 Confused Deputy。
- 链接只带 `work_id`：无法定位到具体 Run/审批，用户回到 Work 后还要找。
- 链接直接渲染发送时快照：用户会批准旧审批。
- 外部链接自动批准：不可接受的安全风险。
- 打开即切换焦点：违背用户明确要求的显式焦点。

### D8 按收件人投影与出网脱敏

**决策**

1. **投影在入箱时生成，按收件人和级别**：
   - `ProjectionLevel::Internal`：本机/本 principal 的 TUI、桌面、应用内。可含 Work 标题、Run 状态、需要什么决定、风险、截止、仓库相对路径（若策略允许）、证据定位（`evidence_id`/摘要，不含原文）。
   - `ProjectionLevel::Public`：邮件、IM、push 等出网渠道。只含 Work 标题（可脱敏）、一行摘要、需要什么决定、截止、只读链接；不含文件路径、绝对路径、环境变量、diff、原始工具输出、证据正文、审批参数、内部 ID 之外的敏感字段。
2. **字段白名单，不是黑名单**：外部投影只从白名单取字段；新增字段默认 `Internal`，要显式标记 `Public` 才能出网。禁止「先拼全文再正则删」。
3. **出网二次脱敏**：即使投影是 Public，adapter 发送前再过一遍 `redact`：URL userinfo、`Authorization`/`Cookie`/`Digest`/`Bearer`、API key/token、私钥块、`KEY=VALUE` 形式的环境变量、home 绝对路径、邮箱/电话（可配置）、长十六进制串。命中记录 `RedactionHit`（位置/规则/哈希），不记录原值。
4. **长度上限**：TUI 标题 80 字节、正文 240 字节（可配置，按终端宽度调整）；系统通知标题 64、正文 256；邮件/IM 标题 200、正文 2KB。超长截断并附「查看详情」链接；截断标记进入审计。
5. **降密审计**：任何 `Internal → Public` 的字段扩展、任何 `override_redaction` 都必须显式配置并写审计（谁、何时、哪条通知、哪个字段）。默认不允许 override。
6. **文案语义来自上游**：`subject_label`、`decision_needed`、验收状态由 human-attention/goal-contract 提供；notify 不改写「执行结束」为「已完成」，不把 `running` 写成「即将完成」。模板只做格式与长度处理。
7. **不把敏感内容放进通知事实**：outbox 只存投影后的字段和摘要；原始证据、工具输出、完整 diff 不进入 notify 的持久化层。需要详情时通过深链回源，并按权限重新读取。

**理由**

通知是最容易绕过权限的出口：它把内容复制到邮件/IM/锁屏，一旦发出就无法收回。deer-flow 在出站正文做 URL userinfo/Authorization/Cookie/Digest 脱敏（R20），说明即使内部系统也需要出网清洗。Myers–Liskov 的 declassification 需要有效权限（R42），Confused Deputy 说明不能借应用权限（R41）。白名单 + 二次脱敏 + 长度上限是可控的最小暴露。

**依据**：R20、R41、R42、R17（长度上限）、R21（通知计数/内容分离）、R59:40/50（验收措辞）。

**反面证据与应对**

- 反面：正则脱敏会漏（编码、分段、图片 OCR）。应对：外部默认 Public 白名单，根本不拼敏感字段；正则是第二道，不是唯一防线；对高风险 Work 可禁用外部渠道。
- 反面：用户希望在邮件里看到 diff/日志。应对：默认不给；提供「仅本机」选项；需要时发摘要 + 深链，不把原文出网。
- 反面：长度上限截断关键信息。应对：标题保留「谁/什么事/要什么」，正文截断处加链接；审计记录截断；不把截断后的正文当完整内容。
- 反面：Public 投影可能仍含商业敏感标题。应对：标题可配置为「有一个 Work 需要你决定」的泛化文案；或按 Work 的 `visibility` 决定是否出网；默认外部不含 Work 标题，只含编号。
- 反面：脱敏误杀正常内容（如代码里的 `token=`）。应对：记录命中但不阻断；高误杀规则可关闭；外部白名单优先，减少依赖正则。

**被否决的备选**

- 依赖邮件/IM 的频道 ACL：频道成员不等于 Work 可见者；ACL 不能做字段级裁剪。
- 发送完整 Work 快照再让渠道脱敏：渠道不可信。
- 只在渲染时脱敏、持久化原文：日志/备份/审计仍泄露。
- 把审批参数摘要放进邮件：args_digest 可被离线猜测/关联；外部只给 approval_id 与链接。

### D9 per-principal ack 水位、端点注册表与多端收敛

**决策**

1. **ack 事实**：`AckFact { principal, notification_id, device_id, kind: Seen | Dismissed | Acted, at_seq, at_ms }`。`Seen` 表示用户看到了通知/目标；`Dismissed` 表示用户主动忽略（不等于看到）；`Acted` 表示用户在应用内完成了动作（打开审批并批准/拒绝、处理询问）。审批决定本身仍由 approval broker 记录，`Acted` 只是通知侧事实。
2. **水位**：per-principal `ack_watermark = max(at_seq)`，单调递增；ack 的 `at_seq` 来自会话/ledger 的单调序号，不依赖墙钟。乱序 ack 不回退水位；重复 ack 幂等。
3. **单条通知的 ack 是 first-wins**：同一 `notification_id` 的第一个有效 `Seen`/`Acted` 生效；后续设备的 `Seen` 只更新自己的端点状态，不再触发提醒。`Dismissed` 不阻止后续 `Seen`（用户可以先忽略再打开）。
4. **端点注册表**：`Endpoint { endpoint_id, principal, channel, address_ref, capability, device_label, last_seen_ms, revoked_at }`。`address_ref` 是凭据/地址引用，不是明文 token。端点可注册、禁用、撤销；撤销后不再投递，历史尝试保留。
5. **多端收敛**：
   - 在线端：dispatcher 通过 event feed 广播 `ack`/`supersede` 事实；其他端收到后取消本地提醒/标记已读。
   - 离线端：重连时带 `since_seq` 拉取 ack 水位与通知状态；不重复弹已 ack 的通知。
   - 本机 TUI：没有常驻推送时，在下次输入/焦点回归/下一回合时拉取；不要求实时。
   - 跨设备：v1 的持久化在会话日志/本机存储，principal 默认本机用户；真正的多设备共享需要 daemon 级存储（见 D11/D13 的落地阶段）。接口按 per-principal 设计，存储可替换。
6. **ack 与审批分离**：`Seen` 不写 approval decision；`Acted` 只表示用户完成了动作，具体决定由 approval broker 的 `Approved`/`Denied` 记录。通知模块不得把 `Acted` 当 `Approved`。
7. **通知删除/隐藏**：`Dismissed` 只影响该端点的展示；不全局删除 outbox 行；outbox 行按保留策略过期。用户「清除全部」写 `Dismissed` 批量事实，不影响未读计数以外的审计。

**理由**

没有 per-principal 水位，多端会各自提醒；没有端点表，无法知道「第二台设备」是谁；把 provider receipt 当 seen，会在用户没看 Kiana 时误判。XEP-0333 明确不处理跨设备同步（R23），Matrix receipt 是 ephemeral（R21），FCM device groups 已弃用（R29），所以必须自建。

**依据**：R13（服务端已读状态）、R21（水位）、R23（跨设备缺口）、R29（端点表）、R16（状态上限）、R50（审批决定独立）。

**反面证据与应对**

- 反面：自建水位在单机 TUI 上显得过度设计。应对：v1 用一个 principal + 少量端点；水位仍必要，因为同一用户可能开多个 TUI/桌面端；未来 daemon 直接复用。
- 反面：`Dismissed` 与 `Seen` 的语义容易被 UI 混用。应对：区分「忽略」与「已读」；未读数只由 `Seen` 决定；`Dismissed` 不减未读，只隐藏。
- 反面：离线端重连可能重复弹旧通知。应对：`since_seq` + ack 水位 + 通知 `fact_seq` 比较；已 ack 的不再弹；只显示「已处理」状态。
- 反面：用户在一台设备批准，另一台仍显示「待审批」。应对：广播 `approval.decided` 事实；其他端刷新；通知状态转 `Superseded`/`Acted`。
- 反面：端点撤销后仍有在途请求。应对：发送前检查端点未撤销；撤销后取消未执行的重试；已在途的结果记为 `Cancelled`/`Failed`，不再重试。

**被否决的备选**

- 每设备独立已读布尔：无法收敛，且用户要重复点。
- 用 provider read receipt 作为全局已读：不可靠且跨设备不一致。
- 删除通知即全局删除：审计丢失，其他端状态不一致。
- 把 `Acted` 当审批决定：越权，破坏 first-wins。

### D10 追加式哈希链审计与投递诊断

**决策**

1. **每个通知一条哈希链**：`AuditRecord { seq, notification_id, event_kind, at_ms, attempt, channel, endpoint_id, request_digest, response_code, error_class, provider_msg_id, renderer_version, projection_digest, prev_hash, entry_hash }`。`request_digest` 是规范化请求的 SHA-256；正文不存原文，只存摘要。敏感字段（地址、token 引用）只存哈希或引用。
2. **链规则**：`entry_hash = SHA-256(prev_hash || canonical_json(record_without_hash))`；第一条 `prev_hash = 0x00…00`。`verify_chain` 逐条校验 `seq` 连续、`prev_hash` 匹配、`entry_hash` 匹配。任何篡改/删除/重排可被发现。
3. **锚定**：每 N 条或每天，把一个 `kiana.notify.audit_root` 自定义条目写入 Work ledger 的会话日志，包含 `notification_id` 范围、`root_hash`、`count`、`at_seq`。锚定条目与 Work 的其他事实同属一个 durable 日志；审计验证可以从锚点重放。v1 不做跨组织 gossip；锚定只保证「本机日志内可验证」，不宣称第三方可证明。
4. **诊断接口**：
   - CLI：`kiana notify status <notification_id>`（状态、尝试、下次重试、最后错误、ack、链接状态）；`kiana notify failed --since`；`kiana notify audit --verify`；`kiana notify explain <notification_id>`（为什么没发/为什么合并/为什么 park）。
   - RPC：`notify.status`、`notify.list`、`notify.audit`、`notify.verify`、`notify.ack`。
   - 事件：`notify.attempt_failed`、`notify.parked`、`notify.expired`、`notify.acked`，用于 UI/告警。
5. **诊断文案**必须能回答：这条通知属于哪个 Work/Run/审批；为什么被合并/取代/过期；最后错误是哪一类；下次什么时候重试；用户是否 ack；链接是否已墓碑。
6. **审计不是验收证据**：`Accepted`/`Sent` 不证明工作完成；README/文档明确。审计只证明「投递侧发生了什么」。
7. **保留**：审计保留期默认与 Work 保留期一致，可配置；过期后删除正文摘要，只保留链头和计数；导出走 data-lifecycle。

**理由**

通知失败最难排查的是「到底发没发、为什么没发、用户看没看」。普通日志会被轮转、可被篡改、字段不全。哈希链 + 锚定提供可验证的尝试历史；Certificate Transparency 的 Merkle 结构证明「日志可被验证」是可行的（R43），但本设计只做单链锚定，不夸大为 CT 级透明日志。

**依据**：R43（哈希链/审计路径/一致性）、R1/R2（attempts/parked/error class）、R51（Work ledger）、R55（会话日志）。

**反面证据与应对**

- 反面：哈希链只能防篡改，不能防「根本没写」。应对：同事务入箱 + 锚定条目 + 启动对账（D13）；审计缺失本身就是诊断信号。
- 反面：链增长大，影响会话日志。应对：按通知分链，锚定按天/批量；审计条目只存摘要；保留期可配；不与正文混存。
- 反面：用户可能把「已发送」当「已验收」。应对：文案与文档明确；`notify.audit` 不进入验收证据链；验收只读 Work ledger 的 verification 事实。
- 反面：敏感信息进入审计（地址、错误响应）。应对：地址/token 只存引用或哈希；错误响应截断并脱敏；`request_digest` 不可逆但可关联。
- 反面：单链锚定不是 CT，不能证明对外部第三方可信。应对：文档明确「本机可验证」；未来若需要跨组织，再引入 Merkle 树/gossip（不在 v1）。

**被否决的备选**

- 只写普通日志：不可验证、易丢字段、无法回答「为什么」。
- 存完整请求/响应：泄露敏感内容，体积大。
- 把审计当验收：混淆投递与工作正确性。
- 一开始就做 CT 级 Merkle/gossip：复杂度高，Kiana 当前没有多组织需求。

### D11 新 crate `kiana-notify` 与集成落点

**决策**

1. **新纯 crate `kiana-notify`**（workspace 成员），只包含：
   - 类型与状态机（`NotificationRecord`、`DeliveryAttempt`、`AckFact`、`Endpoint`、`ChannelCapability`）；
   - 确定性 fold（从事实流重放状态）；
   - 重试/退避/分类/合并/升级策略（纯函数，注入 `Clock`/`Rng`）；
   - 投影与脱敏（纯函数）；
   - 深链构造/解析/墓碑判定（纯函数，输入当前 `WorkSnapshot`/`ApprovalSnapshot`）；
   - 审计哈希链（纯函数）。
   - 依赖仅 `serde`、`thiserror`、`sha2`、`hex`、`kiana-json`；不依赖 tokio、不依赖 session、不做 IO。
2. **集成层 `kiana-session/src/notify/`**：
   - `outbox.rs`：把 `NotificationRecord`/`AckFact` 作为自定义条目写入 `Transaction::append_entry`，与产生事件同提交；读取时从会话日志/fold 恢复。
   - `dispatcher.rs`：单线程 `LocalSet` 内的调度循环；`CancellationToken` 取消；调用 adapter；写 attempt 事实；租约/回收；不阻塞会话主循环。
   - `bridge.rs`：把 `AttentionRequest`/审批/后台终态映射为 `NotificationIntent`；消费 `DeliveryPlan`；不重新分级。
3. **适配器落点**：
   - TUI：`kiana-interactive/src/interactive_mode/events.rs` 与 `kiana-tui/src/terminal.rs`，实现 `TuiAdapter`（OSC 9/能力探测/长度上限/清洗）；把 `Terminal::notify` 作为发送原语，不再直接由回合结束逻辑调用。
   - RPC/桌面：`kiana-rpc-print/src/event_feed.rs` 增加 `notify.*` 事件与 ack 方法；未来桌面壳通过 sidecar 订阅。
   - 系统通知：v1 先复用 TUI/OSC；桌面原生通知在 desktop 壳接入时实现 adapter，不在本 crate 引入 GUI 依赖。
   - 邮件/IM：v1 只定义 adapter trait 与配置，不默认启用；需要外部 HTTP/SMTP 时复用现有 connector/HTTP 栈，不引入新依赖；实现放到独立 feature/可选 crate，避免核心膨胀。
4. **未来 `kiana-notifyd`**：只有当需要跨会话/多进程/多设备共享 outbox 与端点表时才新建 daemon；它复用 `kiana-notify` 的纯逻辑，不重写状态机。v1 不建 daemon。
5. **约束**：所有落盘/协议 JSON 走 `kiana-json::stringify`；不使用 `serde_json::to_string` 直接写盘；单线程 `LocalSet`；`CancellationToken` 显式传递；不升级依赖；新增依赖边需同步 `ARCHITECTURE.md` 附录 A（本设计只新增 workspace 内 crate，外部依赖均为已有 pin 版本）。
6. **与 ADR-015/016 一致**：不参考 Pi/TS 结构，直接按 Kiana Native 的 Work/Agent/Run/Context/Event 抽象实现；`TS 源` 注释不再约束。

**理由**

把纯策略与 IO 分离，才能用确定性测试覆盖状态机、合并、退避、墓碑、脱敏；如果都写在 TUI 或 session 里，测试要起终端/会话，无法证伪。Kiana 的 `kiana-json` 已是共享 JSON 层，复用可保证字节稳定。新增 daemon 会引入跨进程复杂度，v1 不需要。

**依据**：R58（CLAUDE.md 约束）、R55（session/journal 集成）、R52/R53（TUI 落点）、R56（RPC/event feed）、R50（审批集成）、R1/R2（deer-flow 的分层可作为结构参照，不是代码依赖）。

**反面证据与应对**

- 反面：新 crate 会增加编译单元和维护面。应对：纯逻辑 crate，依赖少；比散落在 TUI/session 更易测；workspace 已有 32 个 crate，增加一个可控。
- 反面：纯 crate 与 session 的类型可能重复定义。应对：类型只在 `kiana-notify` 定义；session 只做持久化映射；config 只做配置映射。
- 反面：dispatcher 在 LocalSet 内可能阻塞会话。应对：每次 adapter 调用有超时；调度按批、让出；不在主循环同步等待网络；必要时独立 task（仍 LocalSet）。
- 反面：邮件/IM adapter 需要网络依赖，可能违反「不新增依赖」。应对：v1 不默认启用；需要时用现有 HTTP 栈或独立可选 crate，新增依赖走 ARCHITECTURE.md 审批。
- 反面：未来 daemon 与 v1 的本地存储语义不一致。应对：接口按 per-principal/outbox 设计，存储可替换；fold 纯函数保证同一事实流得到同一状态。

**被否决的备选**

- 全部塞进 `kiana-interactive`：TUI 绑定，无法给 RPC/桌面复用。
- 放到 human-attention 里：注意力与投递耦合，边界重新混乱。
- 先建 daemon：跨进程、权限、部署复杂度高，当前没有多会话需求。
- 用 `serde_json` 直接持久化：违反 Kiana JSON 稳定性约束。

### D12 配置模型、默认值与迁移

**决策**

1. **扩展 `NotificationsSettings`**（在 `kiana-config` 的 schema/defaults 中）：
   - `enabled: bool`（保留现有字段，默认 true）。
   - `channels`: `tui`、`desktop`、`system`、`email`、`im`，每个含 `enabled`、`endpoint_ref`/`credential_ref`、`projection_level`（internal/public）、`max_title_bytes`、`max_body_bytes`。
   - `policy`: `progress_active_window_ms`（默认 30_000）、`progress_idle_window_ms`（默认 300_000）、`coalesce_max_events`（默认 20）、`daily_proactive_cap`（默认 50）、`per_work_min_interval_ms`（默认 30_000）。
   - `retry`: `max_attempts`（8）、`base_ms`（1_000）、`cap_ms`（300_000）、`park_base_ms`（900_000）、`park_max_age_ms`（86_400_000）、`park_max_attempts`（96）、`claim_lease_ms`（60_000）。
   - `escalation`: `approval`、`ask`、`background`、`failure` 的时间表（数组，最多 3 项）；`quiet_hours`；`override_quiet` 仅允许安全失败。
   - `egress`: `external_projection`（默认 public）、`redaction_rules_version`、`allow_internal_paths`（默认 false）。
   - `audit`: `enabled`（默认 true）、`anchor_every_n`、`retention_days`。
2. **默认值安全优先**：外部渠道默认关闭（邮件/IM 需要显式配置凭据）；系统通知在 TUI 有 TTY 时默认开启；`allow_internal_paths=false`；`external_projection=public`；`audit.enabled=true`。
3. **`enabled=false` 语义**：不主动投递到任何渠道，也不创建 outbox 行；只写一条 `suppressed_by_config` 的计数审计（每个事件类型每天最多一次），避免日志爆炸。应用内审批弹窗、inbox 未读仍由 UI/attention 负责，不受此开关影响。用户显式关闭通知不等于「丢掉审批」；审批仍可通过应用内看到。
4. **迁移**：现有 `notifications.enabled` 原样保留；新字段全部 optional，按字段回退到默认值；读取旧配置不报错。首次写入新配置前做一次性备份（与现有 settings 迁移模式一致）；配置带 `schema_version`；未知字段保留（或按现有 raw_object merge 策略），不静默丢弃。
5. **校验**：时间窗口必须 >0 且 ≤ 硬上限；`max_attempts` ≤ 16；`daily_proactive_cap` 有下限（如 5）防止用户误设 0 导致审批提醒被禁；`escalation` 必须单调递增且不超过通知最大 TTL；`external_projection=internal` 需要显式 `declassification_ack=true` 并写审计。
6. **秘密**：`credential_ref` 只存引用，不存明文 token；秘密解析走 `kiana-config` 的 credential 类（env/credential store），不进入 settings 文件、不进入 outbox、不进入审计。
7. **环境变量**：沿用 Kiana 的 env registry 规则；通知相关只允许非秘密开关（如 `KIANA_NOTIFY_DEBUG=1`），不引入新的 A/B 类秘密 env；详细规则以 R58 和现有 config 约定为准。

**理由**

现有配置只有一个 `enabled`（R54），无法表达渠道、重试、合并、升级。新增配置必须向后兼容、默认安全、秘密不落盘。`enabled=false` 不能变成「审批也消失」；审批是工作流的一部分，不是通知。

**依据**：R54（现有 schema/defaults）、R58（配置/依赖约束）、R4（渠道/端点模型）、R50（审批独立）。

**反面证据与应对**

- 反面：配置项过多，用户不会调。应对：提供 `kiana notify doctor` 打印生效值、来源、诊断；默认值覆盖 90% 场景；高级项藏在 `advanced` 或文档中。
- 反面：`enabled=false` 仍创建 outbox 行会让用户觉得「关了还发」。应对：不创建行，只计数；应用内审批仍可见；文档明确。
- 反面：外部渠道默认关闭会让「主动告知」失效。应对：TUI/系统通知默认开；邮件/IM 需要用户显式配置，这是安全默认；首次配置时提示。
- 反面：迁移破坏旧配置。应对：字段级 fallback + 一次性备份 + golden 测试；旧 `enabled` 语义不变。
- 反面：`credential_ref` 解析失败导致渠道永久失败。应对：映射 `ChannelUnavailable`（凭据刷新中）或 `Permanent`（引用不存在/被撤销），并在 doctor 中显示；不静默降级到明文。

**被否决的备选**

- 用环境变量配置每个渠道：秘密泄露、不可审计。
- 把 token 写进 settings：违反秘密管理。
- `enabled=false` 时连 outbox 都不记录且不计数：无法诊断「为什么没提醒」。
- 一次性大迁移所有旧配置：风险高，无必要。

### D13 启动恢复、时钟与过期语义

**决策**

1. **启动 fold**：从最近的会话日志/锚点重放 `kiana.notify.*` 事实，重建 outbox、ack 水位、端点表、审计链。fold 是纯函数；重复事实幂等；未知字段/未知事实类型忽略并计数（向前兼容）。
2. **回收**：所有 `Inflight` 且 `claim_expires_at < now` 的行转 `Pending`，`attempts` 不增加（租约过期不是渠道错误）；已 `Accepted`/`Failed`/`Superseded`/`Expired` 的不动。
3. **过期**：`notify_expires_at < now` 的行转 `Expired`；不补发。审批类通知的过期时间 = min(审批 TTL, 通知 TTL)；审批已决定/过期的，转 `Superseded`/`Expired`。
4. **不追赶**：启动时不重放已错过的进度通知，不补发旧的打断；只发**一条**启动摘要（每 principal 最多一条），列出未读终局、待审批、失败项的数量与入口。摘要本身也是一条 outbox 行，受每日上限和合并规则约束（`Digest` 不合并）。
5. **终局留在 inbox**：启动摘要不替代终局；终局仍在应用内 inbox/Work 时间线中可见；摘要只是提醒。
6. **渠道恢复**：park 的渠道在启动后探测健康；恢复后只发送「仍然有效」的通知（未过期、未 supersede、审批仍待处理）；过期/失效的不补发。
7. **时钟**：注入 `Clock` trait，提供 `wall_ms()` 与 `monotonic_ms()`。租约、退避、窗口用 `monotonic_ms`；TTL/过期/安静时段用 `wall_ms`。启动时若 wall clock 与上次记录差异超过阈值（如 24 小时）或倒退，暂停发送并写诊断，等待用户确认/时间同步；不把时钟跳变当「过期」批量清空。
8. **顺序**：启动恢复按 `ledger_seq` 排序处理事实；同一通知的 supersede/ack 事实在 enqueue 之后；乱序事实由 fold 的状态机拒绝并计数，不崩溃。
9. **崩溃矩阵**：对 enqueue 前、enqueue 后未发送、发送中、发送后未写 attempt、写 attempt 后未 ack 五个点做 failpoint 测试（见 T1），确保每种崩溃后最多丢一次提醒、不会双发同一可见终局。

**理由**

重启是通知系统最容易出错的时刻：卡在 `Inflight` 的行会永久不发；把所有 pending 重放会造成「开机被旧通知轰炸」；用墙钟做过期会被时钟跳变误伤。deer-flow 的 stale claim 回收（R2）和 Kiana 后台 journal 的 at-least-once/ack（R55）提供了结构参照。

**依据**：R2（stale claim）、R17（batch 窗口/终止）、R32/R47（重试风暴）、R51（Work ledger）、R55（journal/ack）、R59:51（真实入口/重启恢复）。

**反面证据与应对**

- 反面：启动摘要本身可能成为新的噪声。应对：每 principal 最多一条；只列未读/待审批/失败；无内容不发；可配置关闭。
- 反面：不补发旧通知会让用户错过停机期间的重要审批。应对：审批在 TTL 内仍有效则保留并进入摘要；已过期的不补发，摘要显示「有 N 条已过期」；这是诚实语义，不是丢消息。
- 反面：时钟跳变暂停发送会影响可用性。应对：只暂停外部渠道，应用内仍可用；写诊断；提供手动恢复；阈值可配置。
- 反面：fold 重放大量事实会慢。应对：定期快照/锚点；只重放锚点之后；纯函数 + 增量 fold；启动预算监控。
- 反面：崩溃在「发送后未写 attempt」会重发。应对：at-least-once 的固有窗口；provider 幂等键 + 正文 ID + 应用内去重；T1 明确验证「可能重复但用户可见终局不重复」；审计记录。

**被否决的备选**

- 启动把所有 pending 立即重发：旧通知轰炸，且过期审批无意义。
- 不回收 `Inflight`：永久卡住。
- 用墙钟做租约：时钟跳变导致误回收/永不回收。
- 每个通知都发启动摘要：噪声。
- 崩溃后要求用户手动清理：不可接受。

## 数据结构与接口草图

以下为 Rust 风格伪代码，字段是设计意图，不等于最终签名。所有落盘 JSON 必须经 `kiana-json::stringify`，不直接用 `serde_json` 写盘。

```rust
use std::collections::BTreeMap;
use std::time::Duration;

pub type NotificationId = String;   // 64 hex chars, sha256(canonical(semantic_key))
pub type ClaimToken = String;       // 64 hex chars, CSPRNG

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PrincipalId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkUid(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RunId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ApprovalId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EndpointId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelKind { InApp, Tui, Desktop, System, Email, Im, Push }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionLevel { Internal, Public }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntentKind { Progress, Final, DecisionRequired, Reminder, Digest, Failure }

/// human-attention 的级别镜像；notify 只消费，不重新判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryLevel { Passive, Inbox, Active, Immediate }

#[derive(Clone, Debug)]
pub struct NotificationIntent {
    pub principal: PrincipalId,
    pub work_uid: Option<WorkUid>,
    pub run_id: Option<RunId>,
    pub approval_id: Option<ApprovalId>,
    pub kind: IntentKind,
    pub attention_level: DeliveryLevel,
    pub subject_key: String,
    pub fact_version: String,        // ledger:<seq> / args:<digest> / verification:<id>
    pub fact_seq: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub delivery_plan: Option<DeliveryPlan>,
}

#[derive(Clone, Debug)]
pub struct DeliveryPlan {
    pub levels: Vec<EscalationRung>,  // 最多 3 级
    pub quiet_hours: Option<QuietHours>,
    pub override_quiet: bool,
    pub channels: Vec<ChannelKind>,
}

#[derive(Clone, Debug)]
pub struct EscalationRung {
    pub after_ms: u64,
    pub channels: Vec<ChannelKind>,
    pub repeat: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryState { Pending, Inflight, Accepted, Failed, Superseded, Expired }

#[derive(Clone, Debug)]
pub struct NotificationRecord {
    pub notification_id: NotificationId,
    pub schema_version: u32,
    pub semantic_key: String,
    pub dedupe_key: String,
    pub coalesce_key: Option<String>,
    pub principal: PrincipalId,
    pub work_uid: Option<WorkUid>,
    pub run_id: Option<RunId>,
    pub approval_id: Option<ApprovalId>,
    pub kind: IntentKind,
    pub state: DeliveryState,
    pub fact_version: String,
    pub fact_seq: u64,
    pub created_at_ms: u64,
    pub notify_expires_at_ms: Option<u64>,
    pub next_attempt_at_ms: Option<u64>,
    pub parked_until_ms: Option<u64>,
    pub attempts: u32,
    pub parked_attempts: u32,
    pub claim_token: Option<ClaimToken>,
    pub claim_expires_at_ms: Option<u64>,
    pub superseded_by: Option<NotificationId>,
    pub projection: RecipientProjection,
    pub audit_seq: u64,
}

#[derive(Clone, Debug)]
pub struct DeliveryAttempt {
    pub notification_id: NotificationId,
    pub endpoint_id: EndpointId,
    pub channel: ChannelKind,
    pub attempt: u32,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub outcome: Option<AttemptOutcome>,
}

#[derive(Clone, Debug)]
pub enum AttemptOutcome {
    Accepted { provider_message_id: Option<String> },
    Sent { provider_message_id: Option<String> },
    Failed { class: ChannelErrorClass, code: Option<u16>, message: String },
    Cancelled { reason: CancelReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelErrorClass {
    Retryable,
    Throttled { retry_after_ms: Option<u64> },
    ChannelUnavailable,
    Permanent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason { Ack, Superseded, Expired, Shutdown, EndpointRevoked }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckKind { Seen, Dismissed, Acted }

#[derive(Clone, Debug)]
pub struct AckFact {
    pub principal: PrincipalId,
    pub notification_id: NotificationId,
    pub device_id: DeviceId,
    pub kind: AckKind,
    pub at_seq: u64,
    pub at_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Endpoint {
    pub endpoint_id: EndpointId,
    pub principal: PrincipalId,
    pub channel: ChannelKind,
    pub address_ref: String,          // credential/address reference, not a secret
    pub capability: ChannelCapability,
    pub device_label: String,
    pub last_seen_ms: u64,
    pub revoked_at_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct ChannelCapability {
    pub max_receipt: ReceiptLevel,
    pub supports_actions: bool,
    pub supports_receipt: bool,
    pub idempotency: Idempotency,
    pub max_title_bytes: usize,
    pub max_body_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReceiptLevel { Accepted, Sent, Delivered, Seen }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idempotency { Strong, Weak, None }

#[derive(Clone, Debug)]
pub struct RecipientProjection {
    pub level: ProjectionLevel,
    pub title: String,
    pub one_line: String,
    pub decision_needed: Option<String>,
    pub risk: Option<String>,
    pub deadline_ms: Option<u64>,
    pub link: Option<String>,
    pub evidence_ref: Option<String>,  // only Internal
    pub renderer_version: String,
    pub redaction_version: String,
    pub body_digest: String,           // sha256(canonical projection)
}

#[derive(Clone, Debug)]
pub struct AckWatermark {
    pub principal: PrincipalId,
    pub seq: u64,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct NotificationLedger {
    pub records: BTreeMap<NotificationId, NotificationRecord>,
    pub attempts: Vec<DeliveryAttempt>,
    pub ack_watermark: BTreeMap<PrincipalId, AckWatermark>,
    pub endpoints: BTreeMap<EndpointId, Endpoint>,
    pub seen: BTreeMap<(PrincipalId, NotificationId), u64>,
    pub audit_seq: u64,
    pub unknown_facts: u64,
}

#[derive(Clone, Debug)]
pub enum NotificationFact {
    Enqueued(NotificationRecord),
    Superseded { notification_id: NotificationId, by: NotificationId, at_seq: u64 },
    AttemptStarted(DeliveryAttempt),
    AttemptFinished { notification_id: NotificationId, endpoint_id: EndpointId, outcome: AttemptOutcome, at_seq: u64 },
    Parked { notification_id: NotificationId, until_ms: u64, reason: ChannelErrorClass },
    Acked(AckFact),
    EndpointRegistered(Endpoint),
    EndpointRevoked { endpoint_id: EndpointId, at_seq: u64 },
    AuditRoot { root_hash: String, count: u64, at_seq: u64 },
}

pub fn fold_notifications<I>(facts: I) -> NotificationLedger
where I: IntoIterator<Item = NotificationFact> { /* deterministic */ }

/// 返回本次应尝试的计划；不执行 IO。
pub fn due_attempt(rec: &NotificationRecord, now_ms: u64) -> Option<AttemptPlan>;

pub struct AttemptPlan {
    pub notification_id: NotificationId,
    pub endpoint_id: EndpointId,
    pub channel: ChannelKind,
    pub attempt: u32,
    pub claim_token: ClaimToken,
    pub claim_expires_at_ms: u64,
}

pub fn classify_error(channel: ChannelKind, err: &ChannelError) -> ChannelErrorClass;

/// full jitter；seed 使测试可复现。
pub fn backoff_ms(attempt: u32, class: ChannelErrorClass, seed: u64) -> u64;

pub fn coalesce_key(intent: &NotificationIntent) -> Option<String>;

pub fn project(
    intent: &NotificationIntent,
    work: &WorkSnapshot,
    approval: Option<&ApprovalSnapshot>,
    level: ProjectionLevel,
    policy: &EgressPolicy,
) -> RecipientProjection;

pub fn redact(text: &str, policy: &RedactionPolicy) -> (String, Vec<RedactionHit>);

pub struct DeepLink {
    pub work_uid: WorkUid,
    pub run_id: Option<RunId>,
    pub approval_id: Option<ApprovalId>,
    pub notification_id: NotificationId,
    pub fact_version: String,
    pub as_of_seq: u64,
}

pub enum LinkResolution {
    Valid(NotificationTarget),
    Superseded { current: Option<NotificationTarget>, reason: String },
    Expired { at_ms: u64 },
    Forbidden,
    NotFound,
}

pub fn resolve_link(link: &DeepLink, current: &WorkSnapshot, now_ms: u64) -> LinkResolution;

pub struct AuditRecord {
    pub seq: u64,
    pub notification_id: NotificationId,
    pub event_kind: String,
    pub at_ms: u64,
    pub attempt: Option<u32>,
    pub channel: Option<ChannelKind>,
    pub endpoint_id: Option<EndpointId>,
    pub request_digest: Option<String>,
    pub response_code: Option<u16>,
    pub error_class: Option<String>,
    pub provider_message_id: Option<String>,
    pub renderer_version: String,
    pub projection_digest: String,
    pub prev_hash: String,
    pub entry_hash: String,
}

pub fn entry_hash(prev_hash: &str, record: &AuditRecord) -> String;
pub fn verify_chain(records: &[AuditRecord]) -> Result<(), AuditError>;

/// 适配器：只做一次尝试，不重试；错误原样返回。
#[async_trait::async_trait]
pub trait ChannelAdapter {
    fn channel(&self) -> ChannelKind;
    fn capability(&self) -> ChannelCapability;
    async fn send(
        &mut self,
        msg: &OutboundMessage,
        endpoint: &Endpoint,
        cancel: &CancellationToken,
    ) -> Result<AttemptOutcome, ChannelError>;
}

pub struct OutboundMessage {
    pub notification_id: NotificationId,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub actions: Vec<ViewAction>,   // 外部只有 Open；Approve/Deny 仅应用内
    pub renderer_version: String,
}

pub enum ViewAction { Open { link: String }, Approve, Deny }
```

配置草图：

```rust
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct NotificationsSettings {
    pub enabled: bool,
    pub channels: NotificationChannels,
    pub policy: NotificationPolicy,
    pub retry: NotificationRetry,
    pub escalation: NotificationEscalation,
    pub egress: NotificationEgress,
    pub audit: NotificationAudit,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct NotificationPolicy {
    pub progress_active_window_ms: u64,   // 30_000
    pub progress_idle_window_ms: u64,     // 300_000
    pub coalesce_max_events: u32,         // 20
    pub daily_proactive_cap: u32,         // 50
    pub per_work_min_interval_ms: u64,    // 30_000
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct NotificationRetry {
    pub max_attempts: u32,        // 8
    pub base_ms: u64,             // 1_000
    pub cap_ms: u64,              // 300_000
    pub park_base_ms: u64,        // 900_000
    pub park_max_age_ms: u64,     // 86_400_000
    pub park_max_attempts: u32,   // 96
    pub claim_lease_ms: u64,      // 60_000
}
```

持久化事实使用自定义条目（名称示意，最终以 `kiana-session` 现有 custom entry 机制为准）：

| 条目类型 | 内容 | 写入时机 |
|---|---|---|
| `kiana.notify.outbox` | `NotificationRecord` | 与 Run/approval/background 事件同事务 |
| `kiana.notify.attempt` | `DeliveryAttempt` + 结果 | 每次尝试结束 |
| `kiana.notify.receipt` | provider 回执提示（不升级 Seen） | adapter 返回时 |
| `kiana.notify.ack` | `AckFact` | 用户显式动作 |
| `kiana.notify.endpoint` | 端点注册/撤销 | 配置/设备变化 |
| `kiana.notify.audit_root` | 审计根与计数 | 每 N 条/每天 |

## 与其他模块的接口

| 模块 | 方向 | 接口 | 契约 | 失败行为 |
|---|---|---|---|---|
| human-attention | → notify | `AttentionRequest { subject, level, urgency, deadline, quiet_hours, delivery_plan, subject_label, decision_needed }` | notify 只消费，不重新分级；缺失 plan 时用 D6 默认表 | 无 request 则不入箱；plan 非法则拒绝并诊断 |
| notify → human-attention | ← | `DeliveryReceipt { notification_id, channel, level, at_seq }`、`AckEvent` | attention 更新自己的 `ReadReceipt`；notify 不写 attention 状态 | ack 重复幂等；旧 seq 不回退 |
| approval-center | → notify | `approval.request`、`approval.decided`、`approval.expired` | 携带 `approval_id`、`work_uid`、`run_id`、`args_digest`、`policy_version`、TTL | 决策/过期触发 supersede；不延长 TTL |
| notify → approval-center | ← | 无决定写入；只提供 `notify.status`/`ack` 查询 | 审批决定只能由 broker 写 | 通知失败不影响审批状态 |
| conversation-focus | → notify | `subject_label`、`run_label`、`message_anchor` | 文案语义由上游给；notify 只格式化 | 缺失时用安全泛化文案 |
| notify → conversation-focus | ← | `AckEvent`、`DeliveryReceipt` | focus 可选择插入「用户已处理」时间线；notify 不直接写时间线 | 时间线失败不回滚 ack |
| goal-contract | → notify | `acceptance_state`、`decision_needed`、`evidence_ref` | notify 不把「执行结束」写成「已验收」 | 缺失验收状态时用「待确认」，不猜测 |
| work-domain / Work ledger | → notify | `WorkSnapshot { work_uid, run_id, state, tip_run_id, ledger_seq, version, visibility }` | 只读；Header 是唯一权威（R51） | 目标不存在 → 墓碑；版本不匹配 → `Superseded` |
| scheduler / background | → notify | `BackgroundTerminal { task_id, terminal_seq, work_id, run_id, status }` | 与 journal 持久化同事务/同 ack 语义 | 终态重复只入箱一次（`(task_id, terminal_seq)`） |
| work_context | → notify | `focus_work(work_uid)`（仅用户确认后调用） | 打开通知只预选，不静默切换焦点（R57） | focus 失败保留当前焦点并提示 |
| TUI / desktop | → notify | `ChannelAdapter` 实现；`ack(notification_id, kind)`；`capability()` | adapter 不重试；ack 只在用户显式动作 | 终端不支持 → `ChannelUnavailable`/`Accepted` 无显示证据 |
| RPC / event feed | → notify | `notify.status/list/ack/audit/verify`；`notify.*` 事件 | 持久 replay + `since`；daemon 接线后可用 | 无 daemon 时仅本机；RPC 失败不影响 outbox |
| config / credentials | → notify | `NotificationsSettings`；`resolve_secret(credential_ref)` | 秘密不进入 settings/outbox/audit | 解析失败 → `ChannelUnavailable`/`Permanent`（按原因） |
| permissions / security | → notify | `can_view(principal, work_uid, projection_level)`；`can_act(principal, approval_id)` | 投影和打开时都检查；失败不泄露存在性 | `Forbidden`；不缓存越权结果 |
| data-lifecycle | ↔ notify | 保留期、导出、删除、墓碑 | 墓碑保留 ID/摘要；正文按保留期删除 | 删除失败不恢复通知；审计记录删除事实 |
| connector-lifecycle | → notify | 端点注册/撤销、渠道健康 | 撤销后不再投递 | 连接器断开 → `ChannelUnavailable` park |

事件/事实的字段契约（最小集）：

- `NotificationIntent` 必须带 `principal`、`kind`、`fact_version`、`fact_seq`；审批类必须带 `approval_id`、`args_digest`、`policy_version`。
- `AckFact` 必须带 `principal`、`notification_id`、`device_id`、`kind`、`at_seq`；`at_seq` 来自单调 ledger，不用墙钟。
- 深链解析输入必须是当前 `WorkSnapshot`/`ApprovalSnapshot`，不能只用 URL 参数。
- 所有跨模块 JSON 走 `kiana-json`；字段名一旦落盘按版本化迁移处理。

## Kiana 现状差距与落地切入点

### 现状（按代码）

| 位置 | 现状 | 与本模块的差距 |
|---|---|---|
| `crates/kiana-session/src/background/journal.rs:10` | 后台终态通知按 `(task_id, terminal_seq)` 最多一次 | 只覆盖后台任务终态；没有通用 outbox、没有渠道、没有重试 |
| `crates/kiana-session/src/background/durable.rs:13-15` | journal 是 at-least-once；`JournalOp::RecordDelivery`/`ConsumeDeliveries`/`MarkNotified`；ack 在消息持久化后 | 可作为「同事务 + ack」的局部范式，但不是跨事件/多渠道 |
| `crates/kiana-session/src/agent_session/tool_policy.rs:98-160` | 构造 `kiana.background-task` 自定义消息；父会话下一回合注入 | 只注入父会话；离开会话/进程就收不到；没有系统通知/邮件 |
| `crates/kiana-interactive/src/interactive_mode/events.rs:127-128` | `should_notify_turn_end` 每个非重试/非中止回合结束都触发 | 缺少注意力分级、合并、安静时段、ack |
| `crates/kiana-interactive/src/interactive_mode/events.rs:248-265` | 后台完成通知；注释承认没有焦点/可见性信号 | 只能「完成即通知」，无法抑制和升级 |
| `crates/kiana-tui/src/terminal.rs:345-357` | `format_terminal_notification` 拼 OSC 9，清洗控制字符 | 无长度上限；无能力探测；不能证明显示 |
| `crates/kiana-tui/src/terminal.rs:1696-1699` | `Terminal::notify` 写 raw 序列 | fire-and-forget，没有回执/重试/审计 |
| `crates/kiana-session/src/approval_broker.rs:34` | `DEFAULT_APPROVAL_TTL_MS = 600_000` | 审批等待只有 TTL，没有主动提醒/升级/回执 |
| `crates/kiana-session/src/approval_broker.rs:148` | first-decision-wins | 通知侧不能写决定；需订阅决定/过期事实 |
| `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:65` | Header 是 Work 状态唯一权威 | 通知不能凭旧载荷改 Work 状态；深链要回源 |
| `crates/kiana-config/src/settings/schema.rs:850-853` | `NotificationsSettings { enabled }` | 只有总开关；缺少渠道/重试/合并/升级/脱敏/审计 |
| `crates/kiana-rpc-print/src/event_feed.rs` | durable replay + `since`，每订阅者有界队列；daemon 接线未加 | 可作为 RPC/桌面推送底座；没有 `notify.*` 与 ack |
| `crates/kiana-session/src/work_context.rs:26,35` | 显式 focus 自定义条目；fail-closed；无静默回落 | 深链打开不能自动改焦点 |
| `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` | approval 绑定/状态机 | 通知不能替代审批；只消费事实 |

### 差距清单

| 编号 | 差距 | 影响 | 落点 |
|---|---|---|---|
| N1 | 没有通用 outbox；通知只在当前进程/会话 | 进程重启、离开会话、后台完成都可能丢提醒 | `kiana-session/src/notify/outbox.rs` + `Transaction::append_entry` |
| N2 | 没有重试/错误分类/park/租约 | 渠道失败即永久丢，或无限重试 | `kiana-notify` 策略 + `dispatcher.rs` |
| N3 | 没有渠道能力表与回执等级 | 把 OSC/邮件当已读，误导用户 | `kiana-notify` + TUI/email/IM adapter |
| N4 | 没有去重/合并/限流 | 每个回合都弹、多个 Work 风暴 | `kiana-notify` 双键 + `bridge.rs` |
| N5 | 没有 ack 水位/端点表 | 多端重复提醒；无法收敛 | `kiana-session/src/notify/ack.rs` + 未来 daemon |
| N6 | 没有版本化深链/墓碑 | 用户点开旧审批/旧验收 | `kiana-notify::link` + `work_context` 集成 |
| N7 | 没有收件人投影/出网脱敏 | 通知泄露路径/日志/审批参数 | `kiana-notify::projection` + config egress |
| N8 | 没有投递审计/诊断 | 无法回答「为什么没收到」 | `kiana-notify::audit` + CLI/RPC `notify.*` |
| N9 | 配置只有 `enabled` | 无法配置渠道/升级/安静时段 | `kiana-config` schema/defaults + doctor |
| N10 | 审批等待没有主动提醒 | 用户离开 TUI 就错过 10 分钟 TTL | `approval_broker` → `bridge.rs` 入箱 + D6 阶梯 |

### 落地阶段

**阶段 1（纯逻辑，可先合入）**

- 新建 `crates/kiana-notify`：类型、fold、状态机、错误分类/退避、双键、投影/脱敏、深链解析、审计链。
- 单元测试 + property test（不依赖 TUI/session）；`cargo check -p kiana-notify`、`cargo nextest run -p kiana-notify`。
- 在 `ARCHITECTURE.md` §5 模块树和依赖边加入 `kiana-notify`；无新外部依赖（`sha2`/`hex`/`serde`/`thiserror`/`kiana-json` 已有）。

**阶段 2（会话集成，端到端可用）**

- `kiana-session/src/notify/`：outbox/attempt/ack/endpoint 事实；dispatcher；bridge。
- 与 approval_broker 集成：`approval.request` 同事务入箱；`approval.decided`/`expired` supersede；TUI 审批面板仍由现有 UI 负责。
- 与 background 集成：后台终态 journal 持久化后入箱；替换/包裹 `take_background_notification_messages` 的通知路径；保留父会话下一回合注入作为兼容。
- 与 config 集成：扩展 `NotificationsSettings`、默认值、迁移、doctor。
- 验收：T1–T15 的确定性测试；单 crate 测试。

**阶段 3（真实入口）**

- TUI adapter：`kiana-interactive` 的 `notify_turn_end`/`notify_background_task_completed` 改为调用 dispatcher；`kiana-tui` 保留 `Terminal::notify` 作为发送原语，增加能力探测和长度上限。
- RPC/event feed：`notify.*` 事件、`notify.ack`、`notify.status`；桌面壳后续接入。
- 深链：TUI 内 `/open` 或点击；解析后预选 Work，不自动切焦点；审批动作仍走现有审批面板。
- 验收：真实 TUI 冒烟（OSC 9 写入、长度截断、ack 后不再提醒）；RPC 集成测试。

**阶段 4（外部渠道与多设备）**

- 邮件/IM adapter（可选 feature）：复用现有 HTTP/connector 栈；默认关闭；先做邮件（SMTP/API），再做 IM。
- daemon/`kiana-notifyd`：只有当跨会话/多设备需求确认后；复用 `kiana-notify`；端点表/水位迁移到 daemon 存储；提供 RPC。
- 验收：外部渠道 mock 服务器；脱敏/长度/回执/重试/熔断；多端 ack 收敛。

### 依赖与约束

- 新 crate 不引入 tokio：纯逻辑；dispatcher 在 `kiana-session` 的 LocalSet 上。
- `kiana-notify` 依赖 `kiana-json` 做规范 JSON；哈希用 `sha2`/`hex`。
- 所有持久化/协议 JSON 走 `kiana-json::stringify`；禁止 `serde_json::to_string` 写盘。
- `CancellationToken` 从 dispatcher 传到 adapter；取消时 adapter 必须尽快返回 `Cancelled`。
- 不升级依赖版本；新增外部依赖需 `ARCHITECTURE.md` 附录 A。
- 不修改 `work_context` 的显式 focus 语义；通知只调用其公开入口。

## 验证与评测

### 确定性测试（可证伪，不依赖真实网络/终端）

测试优先放在 `kiana-notify`（纯逻辑）与 `kiana-session`（事务/恢复）；TUI adapter 用伪终端/捕获写入。

| 编号 | 场景 | 断言 | 类型/位置 |
|---|---|---|---|
| T1 | 在 enqueue 前、enqueue 后、发送中、写 attempt 前、ack 前五个点注入崩溃 | 重启后：有事件必有 outbox（或明确 suppressed）；同一终局用户可见提醒不重复；状态可解释 | failpoint / `kiana-session` |
| T2 | 同一 `semantic_key` 重放 100 次 | 只有一行；`notification_id` 相同；attempt 不重复入队 | property test / `kiana-notify` |
| T3 | 终局、审批、失败与进度同主题连续到达 | 终局/审批/失败各自独立行，不被合并；进度可合并 | unit / `kiana-notify` |
| T4 | 进度窗口内 25 条事件、窗口结束前又来一条 | 窗口不延长；最多 20 条；摘要计数正确；超出部分转摘要/审计，不丢事实 | unit / `kiana-notify` |
| T5 | 新 `fact_version` 在旧行发送前到达 | 旧行 `Superseded` 且 `superseded_by` 正确；新行发送；旧内容不发出 | unit / `kiana-notify` |
| T6 | 各渠道能力表 | TUI/邮件/系统不能产生 `Seen`；push/IM 不能超过 `Sent`；`Delivered` 不产生；只有 ack 产生 `Seen` | unit / `kiana-notify` |
| T7 | 401/403/404/429/超时/渠道未运行/ack/supersede/expiry 的分类 | 映射到四类 + Cancelled；永久错误不重试；429 用 Retry-After；park 不消耗 `max_attempts` | unit / `kiana-notify` |
| T8 | 相同 seed 的 full jitter 与不同 seed | 同 seed 完全可复现；延迟在 `[0, min(cap, base*2^(n-1))]`；无负值/溢出 | unit / `kiana-notify` |
| T9 | 两个 dispatcher 同时抢同一行 | 只有一个拿到 claim；另一个返回 `AlreadyClaimed`；租约过期后可回收；无双重 `Accepted`（同 endpoint） | concurrency / `kiana-session` |
| T10 | 用户在一端 ack，其他端离线后重连 | 水位推进；其他端不再弹；`since_seq` 拉取后状态收敛；重复 ack 幂等；旧 seq 不回退 | integration / `kiana-session` |
| T11 | 审批决定/过期后打开深链 | 返回 `Superseded`/`Expired`；不显示批准按钮；`args_digest`/`policy_version` 不匹配也墓碑 | unit / `kiana-notify` |
| T12 | 外部链接带 `cap` 被转发给另一 principal | `Forbidden`；不泄露标题/存在性；`cap` 过期/篡改拒绝；`cap` 不能 approve | unit / `kiana-notify` |
| T13 | 投影含绝对路径、token、URL userinfo、Cookie、私钥 | Public 投影不含；Internal 按策略；`RedactionHit` 记录规则/哈希不记录原值；外部二次脱敏生效 | unit+golden / `kiana-notify` |
| T14 | 审批 TTL 600s 的模拟时钟 | 0/60/180/300s 触发；600s 停止；ack 取消后续；过期后不补发；安静时段只应用内 | simulation / `kiana-notify` |
| T15 | 启动时存在 `Inflight` 过期、`Pending` 过期、审批已决定、渠道刚恢复 | 回收租约；过期转 `Expired`；不补发旧打扰；只发一条摘要；恢复渠道只发仍有效项 | integration / `kiana-session` |
| T16 | 审计链篡改/删除/重排 | `verify_chain` 失败并指出 seq；锚定后可从锚点重放；删除正文不影响链 | unit / `kiana-notify` |
| T17 | 后台终态 journal 重复/ack 失败/重启 | 与现有 at-least-once 兼容；同一 `(task_id, terminal_seq)` 只入箱一次；ack 后不再注入；跨进程恢复后仍能对账 | integration / `kiana-session` |
| T18 | 时钟倒退/跳跃 24h | 租约用单调时钟不受影响；TTL 不批量误过期；暂停外部发送并写诊断；恢复后继续 | unit / `kiana-notify` |
| T19 | 配置迁移：旧 `enabled`、缺字段、非法值、秘密引用 | 旧配置可读；字段级默认；非法值拒绝并诊断；秘密不落盘；`enabled=false` 不入箱但审批仍可见 | unit / `kiana-config` |
| T20 | 长度上限与截断 | TUI/系统/邮件/IM 各自上限生效；截断标记/链接存在；审计记录截断；不产生超长 OSC 序列 | unit / `kiana-notify` + adapter |

补充要求：

- 所有测试注入 `Clock` 和 `Rng`，不使用真实 `sleep`；单 crate 测试目标 < 30 秒。
- golden 测试覆盖 `notification_id`、`entry_hash`、投影字节、深链字符串；任何字节变化必须是有意的迁移。
- property test 覆盖：任意事实序列 fold 不 panic；重复事实幂等；ack 水位单调；supersede 无环；coalesce 不吞终局。
- TUI 测试用伪终端/写入捕获，不依赖真实终端支持 OSC。

### 评测指标（可观测、可回归）

**硬门禁（CI/发布前必须为 0 或 100%）**

| 指标 | 定义 | 目标 | 失败含义 |
|---|---|---|---|
| 通知丢失率 | 有 L0 事件且未被配置抑制，但无 outbox 行的比例（崩溃矩阵） | 0 | 同事务/恢复设计失败 |
| 重复终局提醒 | 同一 `dedupe_key` 在用户可见层出现多次（不含外部无法去重的 provider 重复） | 0 | 幂等/状态机失败 |
| ack 后提醒 | 用户已 `Seen`/`Acted` 后仍收到同一通知的后续提醒 | 0 | 水位/取消失败 |
| 过期可操作链接 | 打开后仍显示「可批准」的过期/被取代审批 | 0 | 墓碑/解析失败 |
| 越权投影 | Public 投影含 Internal 字段/秘密/绝对路径 | 0 | 投影/脱敏失败 |
| 审计可验证率 | `notify.audit --verify` 通过的链比例 | 100% | 审计写入/链失败 |
| 状态上限违例 | 任何渠道产生超过能力表的等级（如 TUI 产生 Seen） | 0 | 回执语义失败 |
| 启动恢复错误 | 重启后 `Inflight` 永久卡住/旧通知轰炸/丢失有效审批 | 0 | 恢复失败 |

**观测指标（生产/评测集，不设硬阈值，先收集基线）**

| 指标 | 定义 | 用途 |
|---|---|---|
| 首次尝试延迟 p50/p95 | enqueue → 第一次 attempt 开始 | 评估调度是否及时 |
| 审批提醒到达率 | 审批请求在 TTL 内至少一次 `Accepted`/`Sent` 的比例 | 评估渠道可用性 |
| ack 延迟 p50/p95 | 通知 `Accepted` → 用户 `Seen`/`Acted` | 评估提醒是否有效 |
| 每 Work 通知数 | 每个 Work 生命周期内的通知条数 | 评估合并/风暴 |
| 合并率 | 被合并的进度事件 / 总进度事件 | 评估窗口参数 |
| 升级触发率/停止率 | 进入第 2/3 级的比例；ack 停止的比例 | 评估阶梯 |
| 渠道失败分布 | 按错误分类/渠道统计 | 评估 park/熔断参数 |
| 重复外部消息率 | provider 侧重复消息 / 总发送（无强幂等渠道） | 诚实度量 at-least-once |
| 用户 mute/关闭率 | 关闭 `enabled` 或某渠道的比例 | 评估噪声/信任 |
| 链接打开后的动作率 | 打开深链后 approve/deny/处理的比例 | 评估深链有效性 |
| 通知相关投诉/人工诊断次数 | 每千条通知 | 评估可解释性 |

**评测集设计**

- 用固定脚本生成 100 个 Work 的合成事件流（完成、失败、审批、询问、进度、重复、乱序、时钟跳变），跑 10 万条事实的 fold/调度，测吞吐、内存、确定性。
- 用真实 Kiana 会话日志（脱敏）回放，比较「旧路径」与「新路径」的提醒条数、ack 延迟、重复率。
- 对外部渠道用 mock server（SMTP/HTTP）注入 429/5xx/超时/永久错误，验证分类/退避/熔断/审计。
- 对 TUI 用伪终端捕获 OSC 序列，验证长度、清洗、能力降级。

**可证伪条件**

- 如果 T1/T2/T3/T6/T10/T11/T12/T13/T16 任一硬门禁失败，本设计的「持久、去重、回执、深链、审计」核心不成立，必须回退到更小的范围（例如只做应用内 outbox，不承诺多渠道）。
- 如果 10 万条事实回放中 fold 不确定（同输入不同输出）或单次启动 > 1 秒，纯逻辑/快照设计需要调整。
- 如果生产观测显示审批提醒到达率 < 90% 或 ack 后提醒 > 0（硬门禁失败），需要重新评估渠道/水位；不能靠调参掩盖。
- 如果用户 mute 率长期 > 30%，说明默认噪声过高；应下调非终局通知/延长窗口，而不是继续增加渠道。
- 如果外部重复消息率在无强幂等渠道上 > 1%，说明「effectively once」假设不成立；应限制该渠道或改为摘要 + 深链。

## 未解决风险

| 编号 | 风险 | 严重度 | 现状/触发条件 | 缓解 | 残余风险 |
|---|---|---|---|---|---|
| X1 | 没有编码 Agent/Work 审批通知的实证数据 | 高 | 默认窗口/阶梯是判断，不是实验结论 | 参数可配置；先收集基线；A/B 评测 | 可能默认太吵或太安静 |
| X2 | TUI/OSC 无法证明显示 | 高 | 终端不支持/被 multiplexer 吞/窗口不可见 | 最高只报 `Accepted`；UI 文案限定；ack 才算看到 | 用户可能以为已提醒但实际没看到 |
| X3 | 外部渠道泄露/被转发 | 高 | Public 投影不完美；邮件转发；cap 被复制 | 白名单 + 二次脱敏 + viewer 绑定 + 默认关闭外部 | 零日/编码绕过仍有概率 |
| X4 | 审批 TTL 600s 与外部延迟不匹配 | 高 | 邮件/IM 可能几分钟才到 | 180s 发外部；过期墓碑；不补发 | 用户离开时仍可能错过 |
| X5 | 合并掩盖首次失败 | 中 | 进度合并窗口 | 失败/终局/审批不合并；首次失败立即发 | 非失败但重要的进展可能被合并 |
| X6 | 多端最终一致 | 中 | 离线/乱序/时钟 | 水位 + `since_seq` + 幂等；v1 单机 | 极端乱序可能短暂重复 |
| X7 | 审计增长/隐私 | 中 | 每条尝试都写链 | 摘要、锚定、保留期、敏感字段哈希 | 长期日志仍有体积/关联风险 |
| X8 | 脱敏误杀/漏杀 | 中 | 正则 + 白名单 | 外部白名单优先；命中记录；可关闭规则 | 代码/自然语言歧义 |
| X9 | 本地单线程与未来 daemon 的语义漂移 | 中 | v1 LocalSet，未来 daemon | 纯 fold + 可替换存储；接口先行 | daemon 迁移仍需适配 |
| X10 | 深链能力 token 被转发 | 中 | 邮件/IM 链接 | cap 绑定 viewer + 过期 + 只读 | 同一 principal 的共享设备仍可见 |
| X11 | 外部 provider 语义变化 | 中 | APNs/FCM/Slack 政策变化 | 能力表 + adapter 隔离 + 契约测试 | 需要持续维护 |
| X12 | 审批提醒与审批 UI 重复 | 低 | 应用内通知 + 审批弹窗 | 同一 `notification_id` 去重；审批面板为唯一操作点 | UI 可能同时出现两个提示 |
| X13 | `enabled=false` 用户仍错过审批 | 中 | 用户关闭通知 | 审批面板仍可见；文档明确；不把关闭当同意 | 用户主动关闭的后果 |
| X14 | 测试环境无法覆盖真实终端/邮件 | 中 | 伪终端/mock | 分层测试 + 生产观测 | 真实兼容性仍需人工验证 |

**最大的风险**：X1 + X2。没有编码 Agent 通知的实证数据，且 TUI/OSC 无法证明「用户看到了」，所以本模块的参数（窗口、阶梯、上限）和「有效送达」都只能靠确定性不变量 + 生产观测逐步校准；任何声称「已经保证用户看到」的设计都是过度承诺。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 状态说明：`已核实` 表示已打开来源并核对主张；`修正` 表示来源存在但原主张/定位有误，已按核查结果改写；`未核实` 仅出现在附录，不支撑任何决策。本地路径均为绝对路径。

[R1] deer-flow：`notification_deliveries` 持久 outbox 行（claim token、唯一键、payload 快照）。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/persistence/notification_deliveries/model.py:42-64`。核查状态：已核实（本机源码）。

[R2] deer-flow：失败三分类、park、stale claim 回收。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/packages/harness/deerflow/persistence/notification_deliveries/sql.py:34-48,388-417`；`/home/ctyun/code/kiana/reference_project/deer-flow/backend/app/scheduler/notification_delivery.py:419-435`。核查状态：已核实（本机源码）。

[R3] deer-flow：发送前重校验目标/偏好/人工输入。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/app/scheduler/notification_delivery.py:206,268,309,378-420`。核查状态：已核实（本机源码）。

[R4] open-swe：app 优先 + Slack 兜底，ack 最高权威。locator: `/home/ctyun/code/kiana/reference_project/open-swe/openswe/notifications/service.py:24-29,75-87,110-168`。核查状态：已核实（本机源码）。

[R5] Mastra core：通知状态机与 `dedupeKey`/`coalesceKey` 双键。locator: `/home/ctyun/code/kiana/reference_project/mastra/packages/core/src/notifications/types.ts:5,42-56`；`/home/ctyun/code/kiana/reference_project/mastra/packages/core/src/notifications/storage.ts:78-85,103-118,242`。核查状态：已核实（本机源码）。

[R6] Mastra factory：最终报告永不 coalesce，持久通知做「恰好一条」兜底。locator: `/home/ctyun/code/kiana/reference_project/mastra/mastracode/factory/src/tools/reports.ts:22-36,62-82,181,302`。核查状态：已核实（本机源码）。

[R7] Mastra：priority × thread active/idle 的投递策略。locator: `/home/ctyun/code/kiana/reference_project/mastra/packages/core/src/notifications/delivery-policy.ts:15-31,66-89`。核查状态：已核实（本机源码）。

[R8] AutoGPT：原子 claim 去重、失败释放、每用户每日上限。locator: `/home/ctyun/code/kiana/reference_project/AutoGPT/autogpt_platform/backend/backend/notifications/dedupe.py:27-35,69,95`。核查状态：已核实（本机源码）。

[R9] OpenCode TUI：focus-aware 抑制、ANSI 清洗、长度上限。locator: `/home/ctyun/code/kiana/reference_project/opencode/packages/cli-rs/crates/tui/src/features/attention/notify.rs:13-14,89,94,123`；`/home/ctyun/code/kiana/reference_project/opencode/packages/cli-rs/crates/tui/src/features/attention/focus.rs:31-42`。核查状态：已核实（本机源码）。

[R10] Qwen Code / Gemini CLI：按终端能力选择 OSC 9/99/777/BEL，非 TTY 禁用。locator: `/home/ctyun/code/kiana/reference_project/qwen-code/packages/cli/src/services/notificationService.ts`；`/home/ctyun/code/kiana/reference_project/gemini-cli/packages/cli/src/utils/terminalNotifications.ts`。核查状态：已核实（本机源码）。

[R11] Agent Zero：应用内 inbox upsert、未读重置、版本轮询。locator: `/home/ctyun/code/kiana/reference_project/agent-zero/helpers/notification.py:68,89-141,176-183`；`/home/ctyun/code/kiana/reference_project/agent-zero/api/notifications_mark_read.py`。核查状态：已核实（本机源码）。

[R12] A2A 协议：push 只带 taskId，客户端必须 `GetTask` 取权威状态。locator: `/home/ctyun/code/kiana/reference_project/A2A/docs/topics/streaming-and-async.md`。核查状态：已核实。

[R13] GitHub notifications：服务端 thread 已读状态与 `X-Poll-Interval`。locator: `https://docs.github.com/en/rest/activity/notifications`。核查状态：已核实。

[R14] Slack Events API：有界重试（3 次）与失败率熔断。locator: `https://docs.slack.dev/apis/events-api/`。核查状态：已核实。

[R15] Novu Digest：按 subscriber + grouping key 收集，窗口结束只继续一次。locator: `https://docs.novu.co/platform/workflow/digest`。核查状态：已核实。

[R16] Knock：`sent` 与 `delivered` 分级；push/chat 永远不超过 `sent`。locator: `https://docs.knock.app/send-notifications/message-statuses`。核查状态：已核实。

[R17] Knock batch：窗口不可变、新 trigger 终止底层 run、渲染条数有界（默认最多 10 条）。locator: `https://docs.knock.app/designing-workflows/batch-function`。核查状态：已核实。

[R18] RFC 8030：Generic Event Delivery Using HTTP Push；TTL、topic 替换、at-least-once、delivery receipt 可抑制。locator: `https://www.rfc-editor.org/rfc/rfc8030`。核查状态：已核实。

[R19] APNs：`apns-collapse-id` 合并/离线保留语义。locator: `https://developer.apple.com/documentation/usernotifications/sending-notification-requests-to-apns`。核查状态：修正。修正：原引用的 `generating-a-remote-notification` 页面不含该 header；同 collapse id 的请求会 merge 成一条，离线时每个 bundle 只保留一条通知，短时间多条时不保证最新；**不是**「每个 collapse id 只保留最新一条」。

[R20] deer-flow：出站正文脱敏 URL userinfo / Authorization / Cookie / Digest。locator: `/home/ctyun/code/kiana/reference_project/deer-flow/backend/app/scheduler/notification_text.py:41,101-117`。核查状态：已核实（本机源码）。

[R21] Matrix Client-Server API：read receipts（`m.read` / `m.read.private`），receipt 是「截至某事件」的水位。locator: `https://spec.matrix.org/latest/client-server-api/#receipts`。核查状态：已核实。

[R22] XEP-0184：Message Delivery Receipts；只证明到达客户端，不证明已读。locator: `https://xmpp.org/extensions/xep-0184.html`。核查状态：已核实。

[R23] XEP-0333：Displayed Markers；displayed 是累积语义，跨设备同步明确不在范围内。locator: `https://xmpp.org/extensions/xep-0333.html`。核查状态：修正。修正：现标题为「Displayed Markers」（原「Chat Markers」）；作者为 Spencer MacDonald / Daniel Gultsch；规范把 displayed 定义为「all messages up to this point」，并明确不处理同一用户多设备的 displayed 同步；它并未声明「不定义已读回执」，而是定义了 displayed 这种更强的已显示语义。

[R24] FCM message priority 与 Android 通知权限/渠道：投递 best-effort，受 Doze/权限/渠道影响。locator: `https://firebase.google.com/docs/cloud-messaging/android/message-priority`；`https://developer.android.com/develop/ui/views/notifications/notification-permission`；`https://developer.android.com/develop/ui/views/notifications/channels`。核查状态：已核实。

[R25] Apple Mail Privacy Protection：隐藏 IP，发件人无法判断是否打开邮件。locator: `https://www.apple.com/privacy/features/`。核查状态：已核实。

[R26] Amazon SQS FIFO：去重窗口 5 分钟；content-based dedup 只哈希 body，不含 attributes。locator: `https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/FIFO-queues-exactly-once-processing.html`。核查状态：已核实。

[R27] Slack Web API rate limits：每频道每秒 1 条；突发不保证存储/展示；持续超限可禁用应用。locator: `https://docs.slack.dev/apis/web-api/rate-limits`。核查状态：已核实。

[R28] GitHub failed webhook deliveries：失败不自动重投，只能手动 redeliver。locator: `https://docs.github.com/en/webhooks/using-webhooks/handling-failed-webhook-deliveries`。核查状态：已核实。

[R29] FCM device groups 已弃用；建议自存 token 逐端发送。locator: `https://firebase.google.com/docs/cloud-messaging/android/device-group`。核查状态：已核实。

[R30] PagerDuty escalation policies：默认升级超时 30 分钟；首条规则立即；ack 停止升级；整个 policy 最多重复 9 次。locator: `https://docs.pagerduty.com/incident-management/schedules/escalation-policies`（原 `support.pagerduty.com` 301 至此）。核查状态：修正。修正：「最多 9 次」是整个 escalation policy 的上限，不是每条 rule 的上限；单目标规则最少 1 分钟、多目标最少 3 分钟。

[R31] Saltzer, Reed, Clark：End-to-End Arguments in System Design。locator: `https://web.mit.edu/Saltzer/www/publications/endtoend/endtoend.pdf`（ACM TOCS 2(4), 1984, pp. 277–288）。核查状态：已核实。

[R32] Huang et al.：Metastable Failures in the Wild（OSDI 2022）。locator: `https://www.usenix.org/system/files/osdi22-huang-lexiang.pdf`。核查状态：已核实。要点：retry 是 >50% 事故的维持效应；事故常见持续 4–10 小时（35%）；摘要称 22 起/11 组织，正文 Table 1 列出 21 个事故 ID（原文自相矛盾）。

[R33] van der Sijs et al.：Overriding of Drug Safety Alerts in Computerized Physician Order Entry（JAMIA 2006;13(2):138–147）。locator: `https://pmc.ncbi.nlm.nih.gov/articles/PMC1447540/`。核查状态：修正。修正：原 PMC1447541 是 Hsu 的 Reply 信；正确为 PMC1447540；第一作者为 H. van der Sijs；17 篇研究（9 篇有定量数据），override 率 49%–96%，高层级药物过量警报仍有 27% 被 override。

[R34] Phansalkar et al.：Drug–drug interactions that should be non-interruptive in order to reduce alert fatigue（JAMIA 2013;20(3):489–493）。locator: `https://pmc.ncbi.nlm.nih.gov/articles/PMC3628052/`。核查状态：修正。修正：top 50 对的平均 override 率是 95.1%–99.3% 的区间，不是两个独立的平均值；4,077 个 DDI 对 / 158,794 条警报；49 个评审交互中 33 个可非打断式，占 36.21% 警报。

[R35] Iqbal, Horvitz：Disruption and Recovery of Computing Tasks（CHI 2007）。locator: `https://interruptions.net/literature/Iqbal-CHI07.pdf`。核查状态：已核实。要点：27 名用户、两周日志；email 4.28/h、IM 3.21/h、总体 3.74/h；IM 立即响应 71.01%；email 延迟响应 59.2%、平均 7m32s；返回原应用 email 9m33s、IM 8m；27% suspension 超过 2 小时。

[R36] Mark, Gudith, Klocke：The Cost of Interrupted Work: More Speed and Stress（CHI 2008）。locator: `https://www.ics.uci.edu/~gmark/chi08-mark.pdf`。核查状态：已核实。要点：48 名被试；被打断任务更快（20.31/20.60 vs 22.77 分钟）；质量无显著差异；压力/挫败/时间压力/努力显著更高。

[R37] Garcia-Molina, Salem：Sagas（SIGMOD 1987）。locator: `https://www.cs.cornell.edu/andru/cs711/2002fa/reading/sagas.pdf`。核查状态：已核实。要点：长事务拆成可交错的 saga；失败用补偿事务语义撤销已完成动作；不提供隔离。

[R38] Van de Sompel et al.：Memento: Time Travel for the Web（2009）。locator: `https://arxiv.org/abs/0911.1112`。核查状态：修正。修正：论文使用 URI-R/URI-G/URI-M/URI-B 与 `X-Accept-Datetime`，没有 URI-T / `Memento-Datetime`（后者是 RFC 7089 的后续术语）；实验为定性 proof-of-concept，无定量数字。

[R39] Klein et al.：Scholarly Context Not Found: One in Five Articles Suffers from Reference Rot（PLOS ONE 2014;9(12):e115253）。locator: `https://journals.plos.org/plosone/article?id=10.1371/journal.pone.0115253`。核查状态：修正。修正：约 25% 有代表性 Memento 只适用于 Elsevier 与 PMC 在最宽 delta 的比例，不适用于整个语料；arXiv 更低。其余：>3.5M 文章、>1M web 引用、1997–2012、20% STM 文章 reference rot、含 web 引用文章 7/10。

[R40] Zittrain, Albert, Lessig：Perma: Scoping and Addressing the Problem of Link and Reference Rot in Legal Citations（Harvard Law Review Forum 127, 2014-03-17）。locator: `https://harvardlawreview.org/2014/03/perma-scoping-and-addressing-the-problem-of-link-and-reference-rot/`。核查状态：修正。修正：全题含「in Legal Citations」；SCOTUS 49.9%、HLR 26.8%、HRJ 29.9%、JOLT 34.2%；76% 只指 SCOTUS 语料中 353 条 200 状态链接，不能推广到所有 200 链接（期刊 200 状态中仍含被引材料：HLR 68%、HRJ 64%、JOLT 66%）。

[R41] Hardy：The Confused Deputy（ACM SIGOPS OSR 22(4):36–38, 1988）。locator: `https://css.csail.mit.edu/6.858/2020/readings/confused-deputy.html`。核查状态：已核实。要点：编译器用 ambient authority 解析调用者给出的文件名，覆盖 billing 数据；修复是让 invoker 提供 capability，capability 同时标识文件并授权写入。

[R42] Myers, Liskov：A Decentralized Model for Information Flow Control（SOSP 1997）。locator: `https://www.cs.cornell.edu/andru/papers/iflow-sosp97/paper.html`。核查状态：修正。修正：论文 §1 用「declassify (or downgrade)」，正文没有「robust downgrading」；robust declassification 是后续工作术语，不应算作本文结果。论文确有 owner/readers 标签与需有效权限的 declassification。

[R43] Laurie, Langley, Kasper：Certificate Transparency（RFC 6962, 2013-06）。locator: `https://www.rfc-editor.org/rfc/rfc6962`。核查状态：已核实。要点：SHA-256 Merkle Tree Hash；叶子前缀 0x00、内部节点前缀 0x01；audit path O(log n)；consistency proof 节点数上界 `ceil(log2(n)) + 1`；MMD。

[R44] Treat：You Cannot Have Exactly-Once Delivery（2015-03-25）；并见 Two Generals Problem。locator: `https://bravenewgeek.com/you-cannot-have-exactly-once-delivery/`；`https://en.wikipedia.org/wiki/Two_Generals%27_Problem`。核查状态：已核实。要点：exactly-once 不可实现，实践靠幂等/去重；Two Generals 说明有限次握手不能让双方同时确知。

[R45] RFC 7636：Proof Key for Code Exchange by OAuth Public Clients（Sakimura, Bradley, Agarwal; 2015-09）。locator: `https://www.rfc-editor.org/rfc/rfc7636`。核查状态：已核实。要点：公共客户端授权码拦截攻击；redirect endpoint 常用自定义 scheme，恶意应用可注册同一 scheme；PKCE 用 code verifier/challenge。

[R46] Brooker：Exponential Backoff and Jitter（AWS Architecture Blog, 2015-03-04）。locator: `https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/`。核查状态：已核实。要点：full jitter 降低争用；100 个竞争客户端时调用数减少一半以上；网络延迟均值 10ms、方差 4ms（不是服务端处理延迟）。

[R47] Brooker：Timeouts, retries, and backoff with jitter（2019-12-05）；AWS 2021-12 us-east-1 事件复盘。locator: `https://builder.aws.com/content/3EumjoZascWd1oZiEgL8ORlv3qE/timeouts-retries-and-backoff-with-jitter`；`https://aws.amazon.com/message/12721/`。核查状态：修正。修正：文章发布日期是 2019-12-05，不是 n.d.；2021-12 事件是另一份材料。要点：retry 是「selfish」；五层、每层三次重试可把数据库负载放大 243 倍；token bucket 自 2016 年加入 AWS SDK；依赖健康时才重试。

[R48] Nichols, Jacobson, McGregor (Ed.), Iyengar (Ed.)：Controlled Delay Active Queue Management（RFC 8289, 2018-01, Experimental）。locator: `https://www.rfc-editor.org/rfc/rfc8289`。核查状态：修正。修正：TARGET 默认 5ms、INTERVAL 默认 100ms；「理想 TARGET 是 RTT 的 5–10%」是 TARGET 的建议值，不是 INTERVAL；drop 间隔为 `t + INTERVAL/sqrt(count)`；队列不足 1 MTU 不丢。McGregor 与 Iyengar 是编辑，不是作者。

[R49] Android App Links：assetlinks 验证与自定义 scheme 劫持风险。locator: `https://developer.android.com/training/app-links/verify-android-applinks`。核查状态：已核实。要点：HTTPS App Links 需 `assetlinks.json` 验证；验证失败会落到浏览器/选择器；自定义 scheme 可被恶意应用注册（与 R45 的 OAuth 重定向风险同源）。

[R50] Kiana：approval_broker 的 first-wins、TTL、参数绑定。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/approval_broker.rs:8,11,34,148`；`/home/ctyun/code/kiana/docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md:104-106`。核查状态：修正。修正：原引用把「Header 是唯一权威」标在 `WORK-DOMAIN-MODEL.md:37`，实际在 `:65`；`approval_broker.rs:34` 为 `DEFAULT_APPROVAL_TTL_MS = 600_000`；`:148` 为 first-wins。

[R51] Kiana：WORK-DOMAIN-MODEL v2，Header 是 Work 状态唯一权威，run 状态与 `select_tip_run`。locator: `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:7-14,37,65,102-109`。核查状态：修正。修正：「Header 是 Work 状态的唯一权威」在 `:65`，不在 `:37`（`:37` 是 state 枚举）。

[R52] Kiana TUI：`format_terminal_notification` 与 `Terminal::notify` 的 OSC 9。locator: `/home/ctyun/code/kiana/crates/kiana-tui/src/terminal.rs:345-357,1696-1699`。核查状态：已核实（本机源码）。要点：格式为 `ESC ] 9;title: body BEL`；清洗控制字符；无长度上限；写 raw 后无回执。

[R53] Kiana TUI 交互：回合结束与后台完成通知。locator: `/home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/events.rs:127-128,231-265`。核查状态：已核实（本机源码）。要点：`should_notify_turn_end = enabled && !will_retry && !last_assistant_was_aborted`；每个非重试/非中止回合结束触发；后台完成通知注释承认没有焦点/可见性信号。

[R54] Kiana 配置：`NotificationsSettings { enabled }`。locator: `/home/ctyun/code/kiana/crates/kiana-config/src/settings/schema.rs:850-853`；`/home/ctyun/code/kiana/crates/kiana-config/src/settings/defaults.rs:95-100,217`。核查状态：已核实（本机源码）。

[R55] Kiana 后台 journal/durable/tool_policy：at-least-once、`(task_id, terminal_seq)`、ack 后注入。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/background/journal.rs:10`；`/home/ctyun/code/kiana/crates/kiana-session/src/background/durable.rs:13-15,81-83,216-223,367,395-468`；`/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tool_policy.rs:98-160`。核查状态：已核实（本机源码）。

[R56] Kiana RPC/event feed：durable replay、`since`、有界队列、daemon 接线未完成。locator: `/home/ctyun/code/kiana/crates/kiana-rpc-print/src/event_feed.rs`（文件头与 replay 实现）。核查状态：已核实（本机源码）。

[R57] Kiana work_context：显式 focus、checkpoint、fail-closed、无静默回落。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs:26,35`。核查状态：已核实（本机源码）。

[R58] Kiana 工程约束：`kiana-json`、LocalSet、`CancellationToken`、依赖 pin、comment-only 规则。locator: `/home/ctyun/code/kiana/CLAUDE.md`；`/home/ctyun/code/kiana/ARCHITECTURE.md` §4.3、§5、附录 A。核查状态：已核实（本机文档）。

[R59] Kiana Work 设计想法总览（用户想法）。locator: `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md:14,18,40,48,49,50,51`。核查状态：已核实（本机文档）。要点：对话体验不变、事实版本化、显式焦点、独立验收、真实入口。

[R60] Kiana Work 对话记录（用户原话/历史讨论）。locator: `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md:230,325,1167,1179,2562`。核查状态：已核实（本机文档）。要点：:230 工作完成后按通知策略主动告知；:325 通知携带 workId/runId；:1167 后台任务通知主要限于当前进程；:1179 跨进程后台任务、通知、恢复和终态对账；:2562 只有需要用户拍板时才打断他。

### 附录：未核实项（不支撑决策）

以下条目在本次调研中没有取得可打开、可核对的来源，或依赖搜索摘要/二手描述。它们**不用于**任何设计决策，只作为后续验证清单。

| 编号 | 未核实内容 | 为什么未核实 | 后续动作 |
|---|---|---|---|
| U1 | 编码 Agent/Work 审批通知的用户响应时间、合适合并窗口、通知失败后的行为 | 没有找到直接实证研究；WebSearch 配额受限 | 用 Kiana 真实会话做观察性评测；不要引用具体数字 |
| U2 | Pielot 等关于手机通知注意力/打断的研究 | 本次未打开原文 | 若需要移动端默认值，先读原文再引用 |
| U3 | PagerDuty `dedup_key` 的过期/404 语义 | 官方页 404/重定向，未能打开对应页 | 查当前官方文档；本设计不依赖 dedup_key |
| U4 | APNs 详细 payload、priority、collapse-id 离线行为 | 只核对了 collapse 的合并与每 bundle 一条；更细字段未逐项核对 | 实现 iOS adapter 前查官方 payload 文档 |
| U5 | FCM collapse key、Kafka、Tail-at-Scale、DBOS、Horvitz 的具体数字 | 未打开或未核对 | 不作为依据；需要时重新检索 |
| U6 | CRDT（Terry 1994）与多端收敛的具体机制 | 未打开原文 | 本设计用单调水位而非 CRDT；若未来需要并发编辑再研究 |
| U7 | 2024–2026 年通知/告警投递的最新研究 | 搜索配额耗尽，未系统检索 | 补检索；当前结论只基于经典文献与标准 |
| U8 | 锁屏/通知内容泄露的实证研究 | 未找到可打开的定量来源 | 用保守的 Public 投影；不做数字承诺 |
| U9 | 多设备重复弹窗的实证数据 | 没有找到直接研究 | 用自建水位；生产观测 |
| U10 | APNs/FCM 跨版本行为差异 | 官方文档未覆盖所有版本 | adapter 契约测试 + 真机验证 |
| U11 | 邮件/IM 在审批 TTL 内的实际到达分布 | 无公开数据；受服务商影响 | 用 mock + 生产观测；默认 180s 发外部 |
| U12 | 本次 WebSearch 配额限制导致的遗漏 | 会话共享 200 次限制，只成功执行 1 次 | 后续用直接抓取官方文档补全；不声称覆盖全部 |

---

**设计结论**：Kiana 当前只有「当前进程/当前会话的后台终态通知 + 每个回合结束的 OSC 9」；审批有 10 分钟 TTL 但没有主动提醒，event feed 没有 daemon 接线，配置只有总开关。本模块以 `kiana-notify` 纯逻辑 crate + `kiana-session/src/notify/` 集成层落地：同事务 outbox、四类错误与单层重试、双键去重/终局不合并、按渠道能力分级的回执、per-principal ack 水位、版本化深链与墓碑、按收件人投影与出网脱敏、哈希链审计。它不改变 Work 状态机，不替 approval broker 做决定，也不把「已发送」说成「已读」。
