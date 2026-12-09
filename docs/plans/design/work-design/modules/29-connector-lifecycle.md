# 29 外部连接器账号与凭据生命周期

> 模块 id：`connector-lifecycle`。
>
> 一句话：连接器是 Work 离开本机、进入真实外部世界的那道门；本模块负责门上的账号、凭据、入口验签、出口幂等与对账，不负责模型账号，也不负责 MCP 协议本身。

**为什么必须有这个模块。** Work 模式把“一个助手”拆成“多个 Work 的持续执行”：PM 只思考和指挥，Worker 去取证据、改代码、发消息、开 PR、写 CRM [1]。一旦 Work 能对外部系统产生写效应，三个问题立刻变成产品问题：这次写是以谁的身份做的？这个 Work 结束后凭据还能不能被别的 Work 用？超时、重投或重放之后，外部世界到底发生了一次还是两次？如果这三个问题没有确定性答案，Work 隔离、独立验收和“事实带版本”都只是在本地成立，出了机器就不成立。

本模块的设计公理：

1. 任何外部写都必须能回答：谁授权、以谁的身份、对哪个 Work、是否发生、如何对账。
2. 凭据不进入模型上下文、Work 记录、日志、快照；模型只看到 handle 和状态。
3. 失败默认 fail-closed；未知默认按不可逆处理。
4. 本地 WorkGrant 是最终边界；provider scope 是上限，不是授权。
5. 事件先持久化再确认；效应先记账再调用。

## 职责与边界

| 负责 | 具体内容 | 为什么在本模块 |
|---|---|---|
| 连接器清单与版本 | manifest、上游 commit/hash、能力、效应分类、签名能力、限流与订阅声明 | 这些元数据决定后面所有安全动作，不能散落在各 provider 适配器里 |
| 账号安装 | OAuth 授权码、设备码、API key、外部账号绑定、同意范围记录 | 安装是凭据生命周期的起点，也是 principal 与 connector 的绑定点 |
| 凭据状态机 | `Active/Refreshing/NeedsReauth/Revoked/Unconfirmed`、刷新、轮换、撤销、单写者 lease | refresh token 是一次性/可轮换的，必须有一个权威写入者 |
| Work 授权 | `WorkGrant`、`CapabilityGrant`、短时派生凭据、时间盒扩权、Work 结束回收 | Work 隔离必须落到每次外部请求，不能只落在 prompt 或 UI |
| 入口事件 | webhook 原始字节验签、时间戳窗口、secret ring、投递幂等、完成声明、重放 | 入口是外部世界进入 Kiana 的唯一不可信通道 |
| 订阅生命周期 | 订阅创建/续订/过期、`reauthorizationRequired`、`missed`、删除、增量 resync | 订阅与 token 是两条生命周期，混在一起会漏事件或重复订阅 |
| 连接器健康 | 每 installation/方法限流、配额、`Retry-After`、熔断、暂停与恢复 | 外部限流是常态，不能把它当成本地失败或无限重试 |
| 外部写幂等 | `EffectJournal`、稳定 `effect_id`、provider key、`Unconfirmed` 反查、补偿 | 超时后“是否已发生”是连接器最危险的未知 |
| 断开与事件响应 | 一键断开、范围审计、异常检测、供应商事件处置 | 凭据生命周期必须包含“如何安全地结束” |

| 不负责 | 归属 | 边界理由 |
|---|---|---|
| 模型 provider 的认证、刷新、配额 | `kiana-ai` | 模型 token 服务推理请求，连接器 token 代表用户对外部系统行动；存储、刷新、撤销都不同 |
| MCP 传输、工具协议、JSON-RPC | `kiana-mcp` | 本模块复用其 OAuth 协议引擎，但不改协议；MCP server 的 token 只是连接器的一种适配器 |
| 内容信任、注入防御、数据标签 | trust-boundary（模块 18） | 验签只证明“来源”，不证明“内容安全”；webhook payload 进入模型前仍按不可信数据处理 [65] |
| 权限策略、审批 UX、注意力调度 | approval-center（模块 19）与 human-attention（模块 04） | 本模块产生 `Ask/Deny/NeedsUserAuth` 与审批请求，不定义权限规则、审批如何呈现或注意力调度 [63] |
| 连接器能力声明本身 | agent-profile-sdk（模块 09） | 本模块消费 `CapabilityDescriptor` 与 manifest hash，不替 profile 决定“允许哪些能力” [66] |
| 事件触发的 debounce/cooldown/admission | work-scheduler（模块 10） | 本模块只交付“已验签、已持久化、已去重”的 ingress 事件，调度语义归 scheduler [62] |
| 通用工具副作用分类与重试门 | recovery-failure（模块 20） | 模块 20 决定工具能否重试；本模块负责连接器侧 provider 幂等、效应日志与对账 [61] |
| 通用密钥加密实现、OS keychain 抽象 | `kiana-config` / 平台层 | 本模块定义连接器凭据的键、状态与写入协议，复用现有 `AuthStorageBackend` 与锁 [8] |

三个容易混淆的边界，单独说明：

- **不是模型 OAuth。** `kiana-ai` 已经有 `OAuthCredential`、`refresh_stored_oauth_credential` 和 per-provider 串行门 [9]；连接器不能复用那套 provider 键，因为模型 token 的 audience 是模型 API，连接器 token 的 audience 是外部业务系统，二者的撤销、审计、Work 绑定完全不同。
- **不是 MCP OAuth。** `kiana-mcp::oauth` 已经实现元数据发现、动态客户端注册、PKCE、授权码兑换、刷新、`insufficient_scope` step-up、并发 401 共享 in-flight 刷新 [6]；本模块把这套协议引擎当作“OAuth 适配器”，在它外面加 principal/Work 授权、单写者 lease、`NeedsReauth`、入口验签与效应日志。
- **不是 trust-boundary。** 验签通过只说明“这个请求来自持有 secret 的对方”；webhook 里的自然语言、文件名、URL、PR 描述仍然是不可信数据，不能因为“已验签”就升级为系统指令 [65]。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

下表中“来源”一栏区分两种东西：**用户**指 `Kiana_Work_设计想法总览.md` 与历史对话中的直接表述；**调研新增**指为补全实现而引入、并非用户原话的机制。用户没有逐条拍板过这些扩展；本文把扩展写成可执行决策，是为了让它们可被验证和否决，而不是冒充用户意见。

| 编号 | 内容 | 来源 | 对本模块的含义 |
|---|---|---|---|
| U1 | 用户体感仍是同一个助手，但系统围绕可持续的 Work 组织执行 [1:7] | 用户 | 连接器必须服务多个 Work，但不能让“同一个助手”变成“所有 Work 共用一个外部身份” |
| U2 | PM 只思考和指挥，Worker 取证据、执行；Worker 不自行扩大权限、不给自己盖章 [1:15-16,39] | 用户 | Worker 不能持有 installation token，也不能自己发起扩权；只能拿 WorkGrant 派生出的短时 handle |
| U3 | 事实要带版本，区分当前/历史/未知；变动只使相关事实失效，查不到就标未知 [1:18,49] | 用户 | 授权范围、token 健康、订阅状态、外部效应都必须是带时间与证据的事实，不是布尔值 |
| U4 | 回执是结论 + 证据定位 + 适用版本 + 未知项；提交不等于接受 [1:42,50] | 用户 | “已发送”不等于“已确认”；验收必须看到 provider 回执或明确的 `Unconfirmed` |
| U5 | 外部环境要另有有效期或版本来源 [1:58] | 用户 | token 过期、scope 变化、订阅过期、provider 限流都要进入事实层，不能假设一次安装永久有效 |
| U6 | 历史审计发现：凭据拦截是黑名单，只拦 `auth.json`；同目录的 `mcp-auth.json` 不拦；bypass 会连凭据拦截一起关掉 [2:382,483] | 用户（历史审计） | 新模块必须把 `mcp-auth.json` 与连接器凭据纳入凭据地板，且 bypass 不得关闭地板；存储必须按 principal 分区 |
| U7 | 用同一个 DeepSeek、相同仓库快照和相同验收，比较单 Agent、PM+单 Worker、PM+并行；指标是独立验收率、误判完成率、token、耗时 [1:63] | 用户 | 连接器评测必须沿用同一协议，不能只统计“连接器调用成功率”就宣布 Work 更好 |
| E1 | 账号身份与登录名分离：稳定 person id + `(provider, external_id)` 复合键 [10:58] | 调研新增 | installation 的主键必须包含 `external_account_id`，登录名可改，账号不能靠 login 字符串识别 |
| E2 | 用户 token 与系统 token 分离；用户未链接时直接要求认证，不回退系统 token [11:24-45][12:95-110] | 调研新增 | 连接器网关必须有 `NeedsUserAuth`，禁止“平台 token 兜底” |
| E3 | 刷新失败分 definitive/transient；definitive 写 reconnect marker，后续轮次要求用户重连 [18:86-99,250-280] | 调研新增 | `NeedsReauth` 是持久状态，不是一次错误字符串 |
| E4 | 不同 provider 的签名能力不同：Stripe 有 `t`/`v1` 时间戳，GitHub 只有 `X-Hub-Signature-256`，Slack 有时间戳 [22][25][27] | 调研新增 | 签名校验必须按 manifest 声明能力，不能假设所有 webhook 都能做时间窗防重放 |
| E5 | 投递幂等需要 delivery id + 完成声明；失败释放 claim，重投只补未完成部分 [13][14] | 调研新增 | 入口去重不是“见过就丢”，而是“每个 Work 的每个效应只做一次，失败可补” |
| E6 | 订阅有独立生命周期：过期、`reauthorizationRequired`、`missed`、删除 [30][31] | 调研新增 | token 刷新成功不代表订阅还活着；订阅必须单独对账 |
| E7 | 外部写用稳定幂等键 + 请求指纹；同键不同参数报冲突，不产生第二次执行 [17][26] | 调研新增 | `effect_id` 必须由 Work、逻辑动作、意图摘要决定，不能由每次尝试随机生成 |
| E8 | 每 installation 的配额门会在配额耗尽时直接拒绝后续请求，并尊重 reset/`Retry-After` [15:30-130] | 调研新增 | 限流是连接器级状态，不是单个 Worker 的失败；Work 应暂停而不是重试风暴 |
| E9 | 供应链清单要绑定上游 commit/hash 与构建来源；TUF/in-toto 提供签名与溯源 [54][55] | 调研新增 | connector manifest 必须有 hash；升级会改变能力，必须重新声明/审批 |
| E10 | 供应商被攻破时，OAuth token/同意授权会成为爆炸半径；需要断开、审计、最短 TTL [57][58][59] | 调研新增 | 断开连接与供应商事件响应是模块的一等流程，不是运维脚注 |
| E11 | 绑定会话可以无状态、跨副本、600 秒过期、四状态 [19:23-100] | 调研新增 | 安装流程不能依赖进程内内存；重启/多端要能恢复 |
| E12 | 授权可以衰减：token exchange、DPoP、macaroon caveat 都能把“大 token”收窄成“小授权” [37][38][44] | 调研新增 | Work 拿派生凭据而不是 installation token；收窄优先用 provider 机制，provider 不支持时用本地网关 |
| E13 | 账号轮换后，OAuth fetch wrapper 要跟随新账号，不能继续用旧账号的 token [20:83-143] | 调研新增 | 同一 connector 多外部账号时，派生凭据必须绑定 `external_account_id`，不能只按 connector 取 token |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| GitHub Apps | installation access token 短期有效（约 1 小时）；installation token 与 user token 分开；权限按 installation 授予 [21] | “安装”是 provider 能理解的最小授权单位；短 TTL 天然降低泄漏窗口 | 只有 GitHub 的权限模型；没有 Work 维度；user token 仍可能很宽；GitHub 的 webhook 无时间戳 [22] |
| Stripe | webhook 用 `Stripe-Signature: t=...,v1=...`，默认容忍 300 秒；失败重试最长约 3 天；幂等键至少保留 24 小时，同键不同参数报错 [25][26] | 原始字节签名、时间戳窗口、幂等键与请求指纹绑定；重试窗口决定本地去重保留期 | 只覆盖 Stripe 自家 API；24 小时幂等窗口短于长 Work 生命周期；v2 对失败/部分成功的行为与 v1 不同，不能照搬 [26] |
| Slack | `X-Slack-Signature` + `X-Slack-Request-Timestamp`，5 分钟窗口；Events API 要求 3 秒内 ack，失败重试 3 次；Web API 分层限流，429 带 `Retry-After` [27][28][29] | 时间戳 + 签名 + 快速 ack 的完整入口形态；限流按方法/层级处理 | 3 秒 ack 对本地 fsync 很紧，需要 WAL/快速持久化；Slack 的事件类型与工作流语义强绑定 |
| Shopify | webhook 订阅有创建/更新/删除；连续失败后平台可能自动删除订阅；重试按退避 [30] | 订阅是资源，不是一次性配置；删除/失败要进入健康事实并重建 | 自动删除策略是 Shopify 特有；不能假设所有 provider 都这样 |
| Google OAuth | refresh token 可能因测试状态 7 天过期；每个 client 的 refresh token 数量有限（约 100）；支持 incremental authorization [32][33] | per-Work 独立 OAuth 会触发 token 驱逐；逐步授权比一次性全量 scope 好 | 限额与过期策略是 Google 特有；incremental auth 仍不能细到 Work |
| Atlassian 3LO | refresh token 轮换；长期不活跃会过期；3LO 授权粒度仍到 app/user [34] | 轮换与不活跃过期是常态；refresh 必须单写者 | 只覆盖 Atlassian；scope 粒度不足以表达 Work |
| Auth0 | refresh token rotation + 自动 reuse detection；检测到旧 token 复用会作废整个 token family [35] | 单写者刷新与 `NeedsReauth`；复用检测意味着并发刷新是灾难 | 是 IdP 能力，不是连接器业务语义；不解决 Work 授权 |
| open-swe | `UserIdentity` 复合主键 `(provider, external_id)`；用户 token 与系统 token 分离；私有资源校验 actor；事件日志保留 14 天、delivery 窗口 24 小时；`event_claim` 完成声明；GitHub 配额门；1800 秒 stale run 对账 [10][11][12][13][14][15][16] | 账号稳定身份、actor 绑定、delivery 去重 + claim、配额门、stale 对账 | GitHub/线程场景强绑定；`thread` 不是 Work；没有 connector manifest；没有 WorkGrant |
| AutoGPT | credentials manager 的锁包住 OAuth refresh；definitive 刷新失败写 reconnect marker；外部 run 幂等键 24 小时、请求指纹绑定、同键不同请求 422 [17][18] | refresh 锁、reconnect 状态、幂等键与指纹、in-flight 冲突语义 | run 级幂等不是 connector 级；没有 Work 授权；24 小时 TTL 不够长 |
| agentscope | 绑定会话无状态、600 秒、`PENDING/AUTHORIZED/FAILED/CANCELLED`；provider_state 不透明 [19] | 安装会话的状态机与过期；跨副本可恢复 | 绑定完成后没有凭据生命周期；没有 Work/principal 维度 |
| Mastra | OAuth fetch wrapper 跟随账号轮换，按 provider 元数据选择账号 [20] | 多账号场景必须把账号身份带进每次 fetch | 只是 provider wrapper，不是策略/审计层 |
| Kiana MCP OAuth | 元数据发现、DCR、PKCE、授权码兑换、刷新、`insufficient_scope` step-up；并发 401 共享 in-flight 刷新；`invalid_grant` 失效 token [6] | 直接复用为 MCP 连接器的协议引擎 | 无 principal、无 WorkGrant、无持久 `NeedsReauth`、无 lease；`mcp-auth.json` 按 URL 而非 principal 分区 [7] |

**从对比表得到的三个结论。**

1. 主流 provider 的“安装”粒度是 installation/user，不是 Work；Work 级隔离只能由 Kiana 本地授权层补足。把 Work 当作 OAuth client 会同时撞上 token 限额、 consent 疲劳和 provider 审计不可读。
2. 入口和出口是两套不同的幂等：入口靠 delivery id + 完成声明，出口靠 effect id + provider key + 反查。把两者混成一个“消息去重”会漏掉“同一事件触发多个 Work”和“同一 Work 重试多次”两种情况。
3. 所有成熟实现都在“刷新”和“外部写”上做了单写者或 claim；没有看到靠“重试 + last-write-wins”长期稳定运行的例子。

## 研究证据（支持 / 反面，分开列）

### 支持

- **S1 短 TTL + installation 粒度能缩小爆炸半径。** GitHub installation token 约 1 小时有效，且按 installation 授权 [21]；open-swe 把用户身份与外部账号分开，避免 login 改名导致身份漂移 [10]。推论：凭据键必须是 principal×connector×external_account，Work 不拥有 refresh token。
- **S2 refresh token 轮换与 reuse detection 要求单写者。** RFC 9700 把 refresh token 保护列为 BCP；Auth0 的 rotation 在检测到旧 token 复用时作废整个 family [35][36]。推论：并发刷新不是“性能问题”，而是会直接把所有 Work 踢下线。
- **S3 PKCE + state + 精确 redirect 是 native app 的必要防线。** RFC 8252 要求外部用户代理并排除可嵌入 WebView；Fett 等人的形式化分析覆盖授权码拦截 [40][42]；Kiana MCP 已实现 PKCE S256 与 loopback [6]。推论：安装流程不能为了省事退回“粘贴 token”。
- **S4 验签必须对原始字节做，且时间戳/投递 id 是防重放的一部分。** Stripe 用 `t`/`v1` 与 300 秒容忍 [25]；Slack 用 5 分钟时间戳 [27]；GitHub 只有 `X-Hub-Signature-256`，没有时间戳 [22]；HMAC 的定义要求对同一字节序列计算 [41]。推论：先验签再 JSON 解析，且按 provider 能力声明决定时间窗。
- **S5 delivery id + 完成声明可以把“至少一次”收敛成“每个效应一次”。** open-swe 的 `event_claim` 以 `(scope,key)` 先占先得，失败释放，过期可重取，重投只补未完成 [14]；事件日志保留 14 天、delivery 窗口 24 小时 [13]。推论：去重键必须包含 delivery id 和 Work/effect 维度，不能只有一个全局 processed 标记。
- **S6 稳定幂等键 + 请求指纹是外部写的第二道防线。** Stripe 幂等键至少保留 24 小时，同键不同参数报错 [26]；AutoGPT 的 run claim 对同键不同请求返回 422，store 不可用返回 503 而不是继续执行 [17]。推论：`effect_id` 必须由逻辑动作与意图摘要决定；provider key 只是加速器，不是本地事实的来源。
- **S7 超时后的正确动作是“反查/同键重发”，不是“换 key 重试”。** Sagas 用补偿处理可逆动作，Helland 指出跨边界事务只能靠幂等与对账 [45][46]；open-swe 对 1800 秒仍未完成的 pending run 做 reconcile，而不是让它永久挂起 [16]。推论：`Sent` 无 `Confirmed` 必须进入 `Unconfirmed` 并触发反查。
- **S8 连接器级配额门能避免重试放大。** open-swe 的 `QuotaGate` 在配额耗尽时直接拒绝该 installation 的后续请求，尊重 `x-ratelimit-reset` 与 `Retry-After`，并把 hold 上限压到 3600 秒 [15]；GitHub 明确区分 primary/secondary rate limit [24]。推论：429/limit 是“暂停信号”，不是 Work 失败。
- **S9 授权可以衰减，但 provider 支持面有限。** RFC 8693 token exchange、RFC 9449 DPoP、macaroon caveat 都能把宽凭据收窄到特定 audience/持有者/上下文 [37][38][44]。推论：优先用 provider 机制；不支持时用本地网关 + 短 TTL + grant epoch 补足，而不是把 installation token 直接交给 Worker。
- **S10 清单/来源需要版本化。** TUF 处理密钥泄露下的更新安全，in-toto 提供构建链路溯源 [54][55]；Kiana 的 profile SDK 已经用 manifest/version hash 表达能力 [66]。推论：连接器升级必须改变 `manifest_hash`，审批与红队都绑定这个 hash。

### 反面

- **C1 provider 撤销不保证即时生效，甚至不保证可撤销。** RFC 7009 定义了 revocation endpoint 的请求/响应，但没有承诺传播延迟；很多 provider 只让 token 自然过期 [39]。本模块不能把“已调用 revoke”当成“已失效”；本地必须立刻拒绝，provider 侧只能尽力而为。实证缺口见 U6。
- **C2 refresh token 轮换会放大故障。** 一次错误的并发刷新可能触发 reuse detection，作废整个 token family，导致所有 Work 同时 `NeedsReauth` [35][36]。这直接否定了“每个 Work 自己刷新”的方案；也意味着刷新失败不能简单重试。
- **C3 per-Work OAuth 会撞上 provider 限额。** Google 的 refresh token 有数量限制，测试状态还会 7 天过期 [32]；每个 Work 一个 client/token 会造成静默驱逐和 consent 疲劳。D1 因此选择 principal 级 installation，Work 级靠本地授权。
- **C4 签名不等于防重放。** GitHub 的 webhook 签名没有时间戳 [22]；只要 delivery 被重投，签名仍然有效。必须依赖 delivery id 持久化与业务幂等；对没有时间戳的 provider，时间窗不是可选项，而是不适用。
- **C5 provider 重试窗口可能很长，且有的 provider 不自动重投。** Stripe 失败重试可达约 3 天 [25]；GitHub 不自动重投，需要人工 redeliver [23]。本地去重保留期必须覆盖这些窗口，否则“旧投递”会在本地被当成新事件。
- **C6 跨 HTTP 边界没有 exactly-once。** 幂等键只在 provider 的保留窗口内有效（Stripe 24 小时 [26]），超过窗口后同一个 key 可能被当成新请求；本地 `Unconfirmed` 反查是唯一可靠补丁。模块 20 也把“外部系统已执行但本地没记录”列为不可消除的至少一次语义 [61]。
- **C7 重试会放大过载并进入 metastable failure。** 分布式系统的 metastable failure 研究指出，重试风暴会让系统在负载下降后仍无法恢复 [49]；Google SRE 的 retry budget 把“最多 3 次尝试（含第一次）”作为过载保护 [50]；AWS 的 jitter 说明无抖动退避会同步重试 [51]。这否定了“失败就重试到成功”。
- **C8 provider scope 通常不能按 Work 细分。** Google incremental auth 与 Atlassian 3LO 都到 app/user 粒度 [33][34]；provider 侧无法“只撤销 Work A 的 scope”。因此本地 WorkGrant 必须是撤销单位，provider 侧撤销只能到 installation/user。
- **C9 供应商被攻破时，OAuth 同意本身是攻击面。** Salesloft Drift 事件中攻击者利用 OAuth token 横向访问 Salesforce 数据 [57]；CircleCI 事件中攻击者窃取了 SSO 会话 cookie（初始入侵发生在 12 月 16 日，而不是 12 月 22 日的数据外泄阶段，原调研表述已修正）[58]；Microsoft 的 illicit consent grant 说明“用户点了同意”也可能是攻击 [59]。这要求断开、审计、最短 TTL，而不是只做 token 加密。
- **C10 审批/扩权会带来疲劳，且时间盒扩权缺少外部实证。** 模块 04 的注意力原则要求阻塞由阶段与可逆性决定，不由模型每次自选 [63]；但“时间盒扩权”在公开产品中的直接证据不足（U3）。本文仍拍板采用它，因为它是本地收紧手段，不替代 provider 侧撤销；但必须用审批合并、预授权和指标验证，不能假设它一定降低风险。

## 设计决策（D1, D2...）

### D1 凭据归 principal×连接器×外部账号，不归 Work；Work 只拿收窄的授权引用

**决策**

连接器凭据的主键固定为 `(principal_id, connector_id, external_account_id)`。一个 principal 可以对同一 connector 安装多个外部账号，但每个 Work 只绑定一个 installation；跨 Work 复用同一 installation 必须由 `WorkGrant` 显式授权。Work 不拥有 refresh token，也不直接持有 access token。Work 结束/归档只撤销 `WorkGrant`、停止派生凭据、递增 `grant_epoch`，不删除 installation；只有用户显式 disconnect 才删除 installation 凭据。平台不提供“系统 token”回退。

**理由**

refresh token 轮换后旧 token 立即失效，per-Work 各自刷新会互相踢掉；Google 对每个 client 的 refresh token 数量有限制，per-Work 安装会触发静默驱逐 [32]；provider 的 scope 撤销粒度通常到 installation/user，不到 Work [33][34]；Work 是任务，不是安全主体，principal 才是。open-swe 把 `UserIdentity` 建成 `(provider, external_id)` 复合主键，并把 login/email 当作可变属性 [10]，这说明“账号身份”必须独立于显示名，也不能由 Work 代替。

**依据**

[10][11][12][32][35][36][43]。

**反面证据与应对**

- 一个 installation 被攻破会影响该 principal 的所有 Work；provider 侧 revoke 也会一次性影响所有 Work。应对：派生凭据短 TTL、`WorkGrant` epoch、principal 分区、审计；对高风险连接器，如果 provider 支持 Work 级 token，则改为 Work 级 token，否则 fail-closed 要求更窄的 installation。
- 多用户共用一台机器时，principal 不能从 `agentDir` 推断，必须来自登录身份或显式配置；否则“按目录分区”只是假隔离。
- 一个 Work 可能确实需要两个外部账号（例如工作号和个人号）。应对：`WorkGrant` 可以绑定多个 installation，但每个 installation 单独授权、单独撤销；不把两个账号的 token 合并。

**被否决的备选**

- 每个 Work 独立 OAuth 安装：token 爆炸、consent 疲劳、provider 限额，否决。
- 全平台一个系统 token：无法回答“以谁的身份”，违反 actor 绑定；open-swe 在用户未链接时直接报 `GitHubUserAuthRequired` 而不是回退系统 token [12]，否决。
- 把 refresh token 写进 Work record：凭据进入可导出、可投影、可被 Worker 读取的数据面，否决。
- 只按 connector 存一个 token：同一 connector 多账号时互相覆盖，否决。

### D2 每安装一个凭据状态机，刷新是带 lease/fencing 的单写者；definitive 失败进 NeedsReauth

**决策**

每个 installation 一个 `CredentialRecord` 和一个状态机：`Active → Refreshing → Active`；definitive 失败（`invalid_grant`、`invalid_client`、`unauthorized_client`、明确的 `revoked`）进入 `NeedsReauth`；网络错误、5xx、429 进入 `Unconfirmed` 或按有效期继续用旧 token；`NeedsReauth` 只能由新的 `BindingSession` 清除。刷新流程：

1. 按 installation 取 lease（`owner_runtime_id`、`expires_at`、`fence`）。
2. 锁内二次检查 `epoch`；若另一个刷新已完成，直接返回新凭据。
3. 写 `refreshing_intent { old_refresh_hash, started_at }`，不写明文 token。
4. 在 lease 内调用 provider token endpoint；取消只中止“等 lease”，请求已发出后取消记为 `Unconfirmed`，不得用旧 refresh token 再刷一次。
5. 按错误分类：definitive → `NeedsReauth`；transient → 保留旧 token（若未过期）或 `Unconfirmed`；`insufficient_scope` → 交给 D6 的 step-up。
6. 把 token、state、`epoch`、`updated_at` 在同一个锁内原子写回，释放 lease。
7. 进程在“请求已发出、响应未落盘”时崩溃：下一个 lease 持有者看到 `refreshing_intent`；若 manifest 声明 `refresh_rotation=true`，默认 `NeedsReauth`（安全失败），若 `false` 才允许用旧 token 重试。

401 处理只允许一次受控刷新：刷新失败或返回同一 token 就向上抛 typed error，不进入重试循环。

**理由**

refresh token 轮换是一次性的，两个并发刷新会让其中一个拿到 `invalid_grant`，甚至触发 reuse detection 把整个 token family 作废 [35][36]。AutoGPT 明确用 credentials manager 的锁包住 refresh，避免两个调用方花掉同一个单次 refresh token [18]；Kiana 模型侧已经采用 `modify` 内二次检查，但只覆盖等锁取消，连接器侧需要更明确的 provider 语义 [9]。Atlassian 的 refresh token 轮换与 Google 的过期策略说明“长期不刷新”也不可行 [32][34]。

**依据**

[9][18][32][34][35][36]。

**反面证据与应对**

- 锁跨网络会拉长等待。应对：lease 有 TTL，等锁超时返回 `ConnectorError::Unavailable { retry_at }`；调用方拿到的是“稍后重试”，不是“再刷一次”。
- 崩溃时无法判断 refresh token 是否已被消费。应对：`refreshing_intent` + `refresh_rotation` 能力声明；rotation=true 且状态不明时默认 `NeedsReauth`，这是安全失败，不是可用性失败。
- 并非所有 provider 都轮换 refresh token。应对：manifest 声明；rotation=false 时旧 token 可重试，但仍只能单写者。
- provider 可能返回新的 scope（step-up）。应对：记录 granted scope 并交给 D6，不在刷新路径静默接受更宽 scope。
- 5xx/429 可能是 provider 全局故障，不是 token 问题。应对：保留旧 token，交给 D10 的 health/retry budget，不把 installation 标成 `NeedsReauth`。

**被否决的备选**

- 乐观并发刷新、last-write-wins：会烧掉 refresh token，否决。
- 每个 Work 各自刷新：token family 互踢，否决。
- 收到 `invalid_grant` 才重试：已经太晚，而且会触发 reuse detection，否决。
- 只存 access token、不存 refresh token：无法长期运行，否决。
- 把 `NeedsReauth` 当成一次性错误：下一轮仍会尝试刷新，造成重复失败，否决。

### D3 Work 授权是本地 WorkGrant + 短时派生凭据；Work 结束立即本地失效，provider 撤销尽力而为

**决策**

Work 侧只拿 `WorkGrant` 与 `DerivedCredential`（handle，不是明文 token）。派生凭据 TTL 不超过 15 分钟，带 `work_uid`、`installation_id`、`audience`、`grant_epoch`。能 token exchange 的 provider 用 RFC 8693 换 Work 作用域 token；能 DPoP 的用 DPoP；不能的由本模块 gateway 代理注入 installation token，Worker 永远看不到明文。Work 结束/归档立即递增 `grant_epoch`、停止续期、关闭 Work 创建的订阅、尽力撤销 provider 侧 Work 专属 token；不假设 provider revoke 即时生效。

**理由**

Work 隔离必须在“每一次外部请求”上成立，而不是在 prompt 或 UI 上成立。RFC 8693 的 token exchange 允许把 subject token 换成特定 audience 的 actor token；RFC 9449 的 DPoP 把持有者证明绑定到请求；macaroon 的 caveat 说明授权可以比 bearer token 更细 [37][38][44]。open-swe 的 `credential_scope` 在私有资源上校验 actor，`resolve_github_token` 在用户未链接时直接要求认证 [11][12]，这说明“以谁的身份行动”必须是显式检查，而不是默认值。

**依据**

[11][12][33][37][38][43][44]。

**反面证据与应对**

- 本地 gateway 代理是单点，Worker 若读到 installation token 文件就绕过。应对：Worker 只拿 handle；凭据文件在 credential floor 内且沙箱不可读；gateway 在进程内/daemon 内，按请求检查 grant。
- token exchange/DPoP 支持面窄。应对：manifest 声明 capabilities；不支持的 provider 用本地代理 + 短 TTL + deny-list epoch，高风险动作要求 provider 支持 Work 级 token，否则拒绝。
- provider token 的 audience 通常不是 Work。应对：本地 gateway 把 `work_uid` 与 `grant_epoch` 写进审计，并在每次请求注入前检查；provider 侧只能看到 installation，Work 归属由本地账本证明。
- 派生 handle 仍可能被 Worker 转发给外部。应对：handle 绑定调用方 runtime 身份与短 TTL，gateway 校验调用者；转发到外部无效；对高风险动作使用一次性 nonce。
- Work 结束后 provider 撤销失败。应对：本地 epoch 立即拒绝；记录 `revoke_pending` 与重试；在风险报告中明确“provider 侧可能仍有效直到过期”；不把本地撤销成功当成 provider 撤销成功。

**被否决的备选**

- 把 installation token 注入 Worker 环境变量：一行 `env` 就泄漏，否决。
- 每个 Work 独立 OAuth：见 D1，否决。
- 只靠 prompt 说“不要越权”：不是边界，否决。
- 只靠 provider 审计事后发现：太晚，否决。
- 把 installation token 当作 Work token 直接使用：Work 之间没有隔离，否决。

### D4 每次效应尝试都做关系元组检查 + actor/visibility 检查；没有系统 token 回退

**决策**

授权检查采用关系元组 `(principal_id, work_uid, installation_id, resource, action)`。每次效应尝试在 gateway 入口检查一次，并在 401/403 后强制重查；检查同时验证 installation scope、`WorkGrant`、actor 身份与资源可见性。私有资源要求 actor == owner；不匹配时返回 `NeedsUserAuth`，不得回退到 installation token。检查结果按 `grant_epoch` 缓存；epoch 变化或 Work 状态变化立即失效。

**理由**

Zanzibar 的关系元组能把“谁能对什么做什么”从代码里拿出来，但它的读一致性是 external consistency + bounded-staleness snapshot reads，不是“强一致读” [43]；连接器场景可以接受短 staleness，但不能接受越权。open-swe 的 `private_owner_login` 与 `resolve_github_token` 展示了 actor 绑定的必要性：用户未链接时抛 `GitHubUserAuthRequired`，而不是用系统 token 代替 [11][12]。OWASP LLM06 把“过度代理”列为 LLM 应用的主要风险，要求最小权限与显式授权 [56]。

**依据**

[11][12][43][56][63]。

**反面证据与应对**

- 每次调用多一次检查。应对：检查是内存/本地索引，成本低；批量请求可一次检查、逐请求使用。
- 外部系统可能不暴露资源可见性。应对：未知 visibility 一律 fail-closed；只允许显式 public 或已验证 owner 的资源。
- actor 身份可能未知。应对：`NeedsUserAuth` 带 `account_hint`，让用户链接；不猜。
- 缓存可能过期。应对：403 后清缓存并重查；`grant_epoch` 变化立即失效；Work 暂停/归档主动清。
- 外部系统可能允许 installation token 做超出本地 grant 的事。应对：本地 grant 是最终边界；provider 权限只是上限；审计记录“本地拒绝但 provider 本可允许”的情况，便于发现策略漏洞。

**被否决的备选**

- connector 级布尔开关：无法表达资源/动作，否决。
- 模型自检：模型可能被注入或犯错，否决。
- 系统 token 回退：违反 actor 绑定，否决。
- 相信 webhook 里的 actor 字段：入口验签只证明来源，不证明 actor 身份，否决。

### D5 安装是 600 秒可恢复无状态 BindingSession；PKCE + state + 精确 redirect；禁止嵌入式 WebView

**决策**

安装流程是 `BindingSession`，600 秒过期，状态 `Pending/Authorized/Failed/Cancelled`，跨副本无状态（`provider_state` 密封后随会话传递）。强制 PKCE S256、随机 state、精确 loopback redirect `http://127.0.0.1:{port}/callback`，只允许 127.0.0.1，不允许通配/自定义 scheme；使用系统浏览器或应用内浏览器标签，禁止嵌入式 WebView。授权码一次性；校验 `iss`（若 provider 支持）；会话绑定 principal + connector；同意范围记录为安全事件，定期复核。

**理由**

RFC 8252 要求外部用户代理并明确排除可嵌入 WebView；应用内浏览器标签属于可接受的外部用户代理。原调研把它简化成“必须系统浏览器”，这是不准确的，本文按修正后的内容使用 [40]。RFC 9700 与 Fett 等人的形式化分析说明 PKCE、state、精确 redirect 对授权码拦截是必要防线 [36][42]。agentscope 的绑定会话已经采用 600 秒、四状态、无状态跨副本的工程形态 [19]；Kiana MCP OAuth 已经实现 PKCE 与 loopback [6][7]。

**依据**

[6][7][19][36][40][42]。

**反面证据与应对**

- 本机恶意软件可以抢 loopback 端口。应对：随机端口 + state + PKCE + 进程 nonce 绑定；回调只接受一次；端口冲突时重新开始，不复用旧 code。
- 共享机器上浏览器会话可能属于别人。应对：显示确认码/账号提示；共享机器推荐设备码；不允许静默使用已有浏览器会话完成授权。
- 部分 provider 只支持设备码。应对：manifest 声明 `auth_flows`；设备码同样有过期与轮询上限。
- 应用内标签可能不可用。应对：降级到系统浏览器；不降级到“粘贴长期 token”。
- 授权码/令牌可能被日志记录。应对：`SealedSecret` 的 `Debug` 永远脱敏；HTTP 日志只记录 hash/长度；错误消息不回显 token。

**被否决的备选**

- 嵌入式 WebView：可被钓鱼/注入，否决。
- 手工粘贴长期 token：泄漏面大，否决。
- 通配 redirect：授权码可被截获，否决。
- 无 PKCE 的 public client：授权码拦截，否决。
- 长会话（>10 分钟）常驻：增加劫持窗口，否决。

### D6 默认最小 scope；时间盒扩权必须新开 BindingSession 并绑定 approval_id；provider scope 只记录不假设可细分

**决策**

安装默认只请求最小 scope。`CapabilityGrant` 可以时间盒扩权，默认 1 小时、硬上限 24 小时，必须绑定 `approval_id` 和具体 action/resource。provider 返回 `insufficient_scope` 时，只有“该动作确实需要更大 scope”才新开 BindingSession 做 step-up；记录 requested/granted scope 的并集与来源，不能假设 provider scope 可以按 Work 细分。不能撤销单个 Work 的 provider scope；本地 `WorkGrant` 才是撤销单位。高风险连接器若 provider 不支持 Work 级 token，则不允许长期宽 scope，必须在 action 时 step-up。

**理由**

Google incremental authorization 与 Atlassian 3LO 都支持逐步授权 [33][34]；但 provider scope 通常粗粒度，且撤销粒度到 client/user，不到 Work。把“provider 给了什么”如实记录，才能发现“授权比需要更宽”，而不是静默接受。模块 04 的审批原则要求阻塞由阶段与可逆性决定，不由模型每次自选 [63]。

**依据**

[33][34][36][63]。

**反面证据与应对**

- step-up 会打断 Work。应对：Work 启动时预授权已知 action；step-up 只在 action 时发生并批量合并；PM 看到的是 typed blocker，不是一串 OAuth 弹窗。
- 用户可能反复授权。应对：记录已授权 scope，能在本地满足就不再 step-up；时间盒上限 24 小时，过期后重新评估。
- scope 校验不一定可靠。应对：无法校验时 fail-closed；记录 provider 返回的 scope 原文；定期审计“实际使用 scope ⊆ granted scope”。
- 时间盒扩权缺少外部实证（U3）。应对：把它当作本地收紧手段，不作为唯一防线；用指标（审批次数、拒绝率、Work 暂停时长）验证；保留关闭开关。
- provider 可能在 refresh 时返回更宽 scope。应对：D2 记录并交给 D6；默认不接受静默扩权，要求用户确认或回退到旧 token（若仍有效）。

**被否决的备选**

- 安装时请求全部 scope“以后省事”：违反最小权限，否决。
- 静默扩权：用户不知道，否决。
- 模型触发权限变更：模型不能给自己扩权，否决。
- 每个 action 一次 OAuth：不可用，否决。
- 只依赖 provider scope 做 Work 隔离：provider 粒度不够，否决。

### D7 入口先验原始字节，再解析；签名能力按 manifest 声明；验签后只做持久化入队，不同步做外部写

**决策**

`IngressVerifier::verify(headers, raw_body, now) -> VerifiedEvent` 先检查 body 大小/内容类型，再按 manifest 的 `SignatureSpec` 验签。HMAC 对原始字节计算，常数时间比较；secret ring 允许新旧 secret 重叠（每条带 `not_before/not_after`）；多个签名只要有一个有效即通过；拒绝 SHA1/弱算法；时间戳容忍默认 300 秒，按 provider 覆盖（Slack 5 分钟），只有 manifest 声明 `timestamp_header` 时才检查；GitHub 没有时间戳，依赖 delivery id 持久化 + TLS + 可选 IP allowlist [22]。验签通过后才 JSON 解析；原始字节（有上限）与 digest 持久化；先 durable append，再返回 2xx/202；handler 内不做外部写。

**理由**

Stripe 的 `Stripe-Signature` 包含 `t` 与 `v1`，默认容忍 300 秒 [25]；Slack 用 `X-Slack-Signature` + `X-Slack-Request-Timestamp` [27]；GitHub 用 `X-Hub-Signature-256`，没有时间戳 [22]；HMAC 的定义要求对同一字节序列计算 [41]。open-swe 的入口先把事件写入 event log，再用 claim 处理 [13][14]，说明“先持久化再确认”是可工程化的。

**依据**

[13][14][22][25][27][41]。

**反面证据与应对**

- 时间窗会拒绝合法延迟重试。应对：按 provider 配置；记录 `signature_timestamp_skew_ms`；对延迟事件走人工/补偿入口，不放宽全局窗口。
- secret 轮换会导致旧签名失败。应对：secret ring 重叠 + 每条 secret 的有效期；轮换期间同时接受新旧；过期后拒绝。
- 本地时钟漂移。应对：注入 `Clock`，测试用固定时钟；生产要求 NTP；偏差超过阈值告警。
- 没有时间戳的 provider 仍可重放。应对：delivery id 持久化 + 业务幂等 + 保留期覆盖人工重投；不能声称“签名防重放”。
- provider 可能不签所有 header/body。应对：manifest 声明签名覆盖范围；未声明为“可验签”的 connector 不允许启用 webhook 入口。
- ack 预算与 fsync 冲突。应对：WAL/批量 fsync；先写 append-only 日志再解析；ack 前只保证 durable，不做业务处理；Slack 3 秒预算用本地 WAL 满足 [28]。
- 验签通过不等于内容安全。应对：把 payload 标记为 untrusted data，交给 trust-boundary [65]；本模块不把 webhook 文本升级为指令。

**被否决的备选**

- 先 JSON 解析再验签/重新序列化后验签：字节可能变，签名失效或可被绕过，否决。
- 只配置一个 secret：轮换期间必然中断，否决。
- 没有时间戳的 provider 也做时间窗：没有可验证的时间源，否决。
- 同步处理后再 ack：provider 会超时重投，放大器效应，否决。
- 只信来源 IP：IP 可伪造/共享，否决。
- ack 前不写盘：崩溃即丢事件，否决。

### D8 两层去重 + 完成声明；重放只补未完成的工作，不重做已完成副作用

**决策**

入口去重分两层：

1. **投递层**：`(installation_id, delivery_id)` 唯一；记录 `received_at`、`provider_event_time`、`raw_digest`、`payload_ref`。默认保留 30 天，覆盖 Stripe 约 3 天重试 [25] 与 GitHub 人工 redeliver [23]；raw payload 可只保留 14 天，保留 digest 与业务键。
2. **业务层**：`(connector_id, external_object_id, event_type, event_version, payload_digest)`；用于识别“不同 delivery 的同一业务事件”，也用于防止 provider 重发时改 delivery id。

完成声明：`(delivery_id, work_uid, effect_id)` 一条 claim，TTL 大于该效应的最大执行时间；处理前 claim，失败释放，成功保留；重放时用 `held` 检查，只处理未 claim 的 Work/effect；一个 delivery 可以 fan-out 到多个 Work，各 Work 独立 claim，不设全局 processed 标记。claim 过期后可重取；后台 purge 过期 claim。

**理由**

open-swe 的 `event_claim` 以 `(scope,key)` 先占先得，失败释放，过期可重取；事件日志保留 14 天、delivery 窗口 24 小时 [13][14]。Stripe 的重试窗口约 3 天 [25]；GitHub 不自动重投但支持人工 redeliver [23]。如果只按 payload hash 去重，会误杀合法的重复业务事件；如果只按 delivery id 去重，会漏掉“同一事件被 provider 用不同 delivery 重发”的情况。

**依据**

[13][14][23][25][61][62]。

**反面证据与应对**

- 合法重复事件（同一对象同一类型但确实是两次操作）会被业务键误杀。应对：业务键包含 `event_version` 与 `payload_digest`；对无法区分的 provider，保留 delivery 层去重，业务层只做提示，不直接丢弃。
- claim TTL 小于实际执行时间，会导致重复执行。应对：claim 与 effect 的 deadline 绑定；长任务心跳续租；effect 本身也要幂等（D11）。
- 存储增长。应对：分区、批量 purge、只保留 digest/业务键；raw payload 有上限。
- 多 Work fan-out 时，一个 Work 成功、另一个失败，重投只应补失败的。应对：claim 粒度到 `(delivery_id, work_uid, effect_id)`；成功 claim 保留，失败 release；重投先查 held。
- provider 重投时改了 delivery id。应对：业务层键 + payload digest；仍无法识别时按新事件处理，但 effect 的稳定 id 由逻辑动作决定，仍能防重复副作用。

**被否决的备选**

- 只按 payload hash 去重：会误杀合法重复事件，否决。
- 只按 delivery id 去重：会漏掉不同 delivery 的同一业务事件，否决。
- 一个全局 processed 标记：无法 fan-out 到多 Work，否决。
- 处理前就 ack/标记完成：失败后无法补，否决。
- 没有完成声明：重放会重做已完成副作用，否决。

### D9 事件时间与处理时间分离；per-subject watermark；迟到事件使相关事实 Unknown 并触发 resync，不重排已提交效应

**决策**

`IngressEvent` 同时记录 `provider_event_time` 与 `received_at`；不假设全局顺序，也不按到达顺序排序。每个 subject（外部对象/资源）维护 watermark；事件时间早于 `watermark - allowed_lateness`（默认 5 分钟）视为迟到。迟到事件不丢弃：把受影响事实标为 `Unknown { since: T }`，触发一次 resync（列出当前资源状态或按 cursor 拉取），不重写已确认的外部效应。只有 provider 提供单调序号时才使用序号；否则用 provider event id + 时间，但时间不参与“谁先谁后”的最终判定。

**理由**

MillWheel 用 watermark 处理乱序流，明确“watermark 之前的数据可能迟到” [47]；Dataflow Model 讨论事件时间/处理时间与窗口，但原论文并没有使用“allowed lateness”这个词，该术语更多出现在 Beam/Flink 的实现文档中，本文按修正后的归属使用 [48]。open-swe 的事件日志以接收时间与保留窗口做重放，不声称全局顺序 [13]。外部系统的事实比“本地事件顺序”更可靠，因此迟到时应该回到源头对账。

**依据**

[13][47][48]。

**反面证据与应对**

- idle subject 的 watermark 不前进。应对：per-subject idle timer；长时间无事件时 watermark 停在最后事件时间，不强行推进。
- 迟到事件可能导致长时间 `Unknown`。应对：resync 任务有 deadline；无法恢复时保留 `Unknown` 并让 PM 决定，不伪造 Current。
- resync 可能很贵/不完整。应对：优先用 provider 的 list/changes API + cursor；只对受影响 subject；限制并发。
- 不重排已提交效应可能与外部真实顺序不一致。应对：对顺序敏感的动作在 effect 前查询当前状态；必要时要求用户确认；不自动回滚已确认动作。

**被否决的备选**

- 全局事件顺序：webhook 不保证，否决。
- 按 `created` 字段排序：字段可能缺失/不可信，否决。
- 丢弃迟到事件：会永久丢事实，否决。
- 假设 webhook 按顺序到达：provider 不承诺，否决。

### D10 连接器级配额/健康治理；429/limit 是暂停信号，不是失败；重试预算 <10%，最多 3 次

**决策**

`RateGovernor` 按 installation/workspace/method 维护 token bucket，读取 `x-ratelimit-remaining/reset`、`Retry-After`；hold 上限 3600 秒；secondary limit 对该 installation 的所有 resource 生效；half-open 只放一个探测请求。`RetryPolicy` 使用 full-jitter 指数退避，最多 3 次尝试（含第一次，即最多 2 次重试），重试预算 <10%（按 1 分钟成功请求数计）；非幂等外部写在 `EffectJournal` 之外不自动重试。`ConnectorHealth` 状态 `Healthy/Degraded/Paused/Blocked`；429/limit 转 `ConnectorError::RateLimited { retry_at, scope }`，Work 进入带 `resume_at` 的暂停，不是失败。熔断：30 秒窗口错误率 >50% 且样本 ≥20 时打开；半开探测 1 个请求。

**理由**

open-swe 的 `QuotaGate` 在配额耗尽时直接拒绝该 installation 的后续请求，尊重 reset/`Retry-After`，hold 上限 3600 秒 [15]；GitHub 区分 primary/secondary rate limit [24]；Slack 分层限流并返回 429/`Retry-After` [29]。Google SRE 的过载处理把“最多 3 次尝试（含第一次）”作为 retry budget 的一部分 [50]；AWS 的 jitter 说明无抖动退避会同步重试 [51]；metastable failure 研究说明重试风暴会让系统在负载下降后仍无法恢复 [49]。

**依据**

[15][24][29][49][50][51]。

**反面证据与应对**

- 暂停会拖住 Work。应对：`resume_at` 可见；PM 可以选择改走只读/其他 connector；用户发起的单次动作可以插队，但仍受限流。
- 配额在多个 Work 间共享，公平性难。应对：per-work 子配额 + 加权公平队列；一个 Work 不能耗尽整个 installation；高优先级动作有保留额度。
- 健康状态抖动。应对：连续 N 次失败才降级；半开探测；恢复需要一次成功；记录状态变化。
- 重试预算可能误杀合法重试。应对：预算只约束后台重试，不约束用户显式重试；按 connector 可配置；指标监控“被预算拒绝的请求”。
- provider 的 reset 时间可能不可信（远未来）。应对：hold 上限 3600 秒；到期重新探测；不无限信任。
- 429 也可能是 token 问题。应对：先检查 `Retry-After`/reset；若无，按 D2 做一次受控刷新；仍 429 则按限流处理。

**被否决的备选**

- 失败就重试到成功：重试风暴/重复副作用，否决。
- 每个 Work 独立配额：provider 按 installation 限流，本地独立配额是假象，否决。
- 把 429 当永久失败：Work 会误判，否决。
- 在 Worker 内 sleep 等待：占用执行槽、不可取消，否决。
- 没有熔断：一个坏 connector 拖垮所有 Work，否决。

### D11 外部写先记账后调用；effect_id 稳定、provider key 只作第二道；超时进 Unconfirmed，反查/同键重发，绝不换 key 重试

**决策**

`EffectJournal` 的条目状态：`Intent → Sent → Confirmed | Unconfirmed | FailedDefinitive | Compensated | NeedsManualReconciliation`。`effect_id = SHA-256(domain || work_uid || effect_slot || intent_digest)`：

- `effect_slot` 是计划中的稳定逻辑动作 id，不是 `tool_call_id`，跨重试/重启不变。
- `intent_digest` 是对规范化参数（kiana-json 序列化）与目标资源的摘要；参数变化产生新 `effect_id`，需要重新审批（若不可逆）。
- 在发起网络请求前写 `Intent`；写失败则不执行（fail-closed）。
- `Sent` 记录 `request_digest`、`provider_key`、`attempt`；provider 支持幂等键时使用 `effect_id` 作为 `Idempotency-Key`。
- 成功写 `Confirmed`，记录 `external_id`、`response_digest`；超时/网络错误写 `Unconfirmed`，不是 `Failed`。
- 每个 `effect_id` 同时只允许一个 in-flight attempt（lease/fence）；并发调用返回 `Busy` 或等待。
- 恢复：扫描 `Sent` 无 `Confirmed`：先按 `external_id`/请求 key 反查 provider；若 provider key 仍在保留窗口内，用同一 key 重发；否则标 `Unconfirmed`，进入人工对账；永远不生成新 key 重试。
- 与模块 20 的 `dispatch_id` 关联：模块 20 决定工具能否重试，本模块记录连接器效应与 provider 语义 [61]。

**理由**

Stripe 的幂等键与请求绑定，同键不同参数报错，至少保留 24 小时 [26]；AutoGPT 的 run claim 对同键不同请求返回 422，store 不可用返回 503 而不是继续执行 [17]；模块 20 已经把“派发前写 dispatch、结果不明写 outcome_unknown”作为通用工具协议 [61]；Sagas/Helland 说明跨边界只能靠幂等与对账 [45][46]。

**依据**

[17][26][45][46][61]。

**反面证据与应对**

- provider key TTL 短于 Work 生命周期。应对：key 过期后走反查；反查不到就 `Unconfirmed`，人工确认；不换 key 重试。
- 有些 provider 不支持幂等键（邮件、IM）。应对：manifest 标 `IdempotencySupport::None`；这类动作默认不可逆，必须预审批 + 单次尝试 + 人工确认；失败只对账，不自动重试。
- 反查接口不存在/不完整。应对：优先使用 provider 的 list/search by external id；没有就 `NeedsManualReconciliation`；在 UI 中给出“可能已发生”的明确提示。
- `effect_id` 因计划编辑而变化。应对：`effect_slot` 稳定；计划编辑器保留 slot；如果 slot 必然变化，视为新动作，旧动作先对账。
- journal 写延迟。应对：批量 fsync/WAL；只对不可逆/可补偿动作强制 durable；只读不记。
- 并发 attempt 造成重复。应对：lease + fence；同一 `effect_id` 只允许一个 `Sent`；其他返回 `Busy`。
- 模块 20 与本模块都记日志造成重复。应对：职责分离：20 记 `dispatch/result`（工具级），29 记 `effect`（连接器级）；用 `dispatch_id` 关联，不互相复制 provider key。

**被否决的备选**

- 只依赖 provider 幂等键：key 过期/不支持时无解，否决。
- 每次重试生成新 key：必然重复副作用，否决。
- 超时直接标 Failed 并重试：会重复发送，否决。
- 只在内存里记 journal：崩溃即丢，否决。
- 把 `tool_call_id` 当 `effect_id`：重试/重放会变，否决。

### D12 效应可逆性四分类；不可逆动作必须预审批，失败只对账不自动补偿；可补偿动作用幂等 saga

**决策**

每个 connector action 在 manifest 中声明 `EffectClass`：

| 类别 | 判定 | 失败/超时动作 | 例子 |
|---|---|---|---|
| `ReadOnly` | 无持久副作用 | 可自由重试 | 列表、搜索、读取 |
| `Idempotent` | 有写但带前置条件/内容哈希/幂等键可证明安全 | 同 key 重试 | 带 `If-Match` 的更新、带幂等键的创建 |
| `Compensable` | 有写但可用语义补偿撤销 | 先记录补偿意图，再恢复；补偿失败可见 | 删除草稿、回退标签、关闭刚创建的 issue |
| `Irreversible` | 不可证明幂等、不可补偿 | 预审批；单次尝试；超时只对账 | 发邮件/消息、公开发布、付款/退款、删除外部对象、改权限 |
| `Unknown` | 无法分类 | 按 `Irreversible` 处理 | 未注册的 connector action |

不可逆动作的审批绑定 `(effect_id, intent_digest, approval_id)`，一次性、带过期；参数变化即新 effect + 重新审批。可补偿动作注册补偿 action（自身也带幂等键），按逆序执行；补偿失败写 `NeedsManualReconciliation` 并通知。不可逆动作永不自动补偿；只记录部分完成并请用户处理。

**理由**

Sagas 用补偿处理可逆的分布式事务，但补偿本身也可能失败 [45]；模块 20 的四类效果分类已经把 `UnsafeToRetry` 定义为“不可证明幂等、不可补偿”，并要求未知 fail-closed [61]；模块 04 的审批原则要求不可逆动作在阶段边界上阻塞 [63]；OWASP LLM06 要求对高影响动作做显式授权 [56]。

**依据**

[45][56][61][63]。

**反面证据与应对**

- 分类可能错（工具自称只读却写盘）。应对：manifest 声明 + 运行时审计；未知默认不可逆；发现分类错误按安全事件处理并回退。
- 补偿可能失败或产生新副作用。应对：补偿 action 也记录 journal；失败可见；不自动重试不可逆补偿；人工对账。
- 邮件/消息已送达无法撤销。应对：归为 Irreversible；预审批 + 单次 + 人工确认；不提供“自动撤回”假象。
- 审批疲劳。应对：按 Work/阶段批量审批；对低风险动作用策略预授权；只对不可逆/扩权逐次审批。
- 用户可能误点批准。应对：审批显示 effect 摘要、目标、不可逆标记、证据；默认拒绝；高风险动作要求二次确认。

**被否决的备选**

- 所有动作自动补偿：不可逆动作无法补偿，否决。
- 不做补偿：可逆动作失败会留下垃圾状态，否决。
- 每次工具调用都审批：疲劳且无法表达“同一意图重试”，否决。
- 审批不绑定 intent digest：参数变了仍复用批准，否决。
- 把 `Unknown` 当 `Idempotent`：fail-open，否决。

### D13 所有等待外部状态都有 deadline 和 sweeper；超时转 Unconfirmed/Unknown，不允许无限 pending

**决策**

每个等待外部状态都有 `WaitState { deadline, reason, next_action }`，`next_action` 只能是 `Query | ResendSameKey | AskUser | Resync`。默认 deadline：OAuth 安装 600 秒（D5）；webhook 处理 5 分钟；外部效应确认 30 分钟（provider 可覆盖）；订阅续订提前 24 小时；stale run 对账 1800 秒。后台 sweeper 每 60 秒（带 jitter）扫描：`Refreshing` lease 过期、`Sent` 超时、订阅 `Expiring` 过期、`Pending` 绑定会话过期；把结果转成 `Unconfirmed`/`Unknown`，创建 attention item，不自动取消 Work。

**理由**

open-swe 对 1800 秒仍未完成的 pending run 做 reconcile，避免线程永久 busy [16]；GitHub 不自动重投失败 delivery [23]；Microsoft Graph 的订阅有 `reauthorizationRequired`/`missed` 生命周期 [31]。没有 sweeper 的等待会变成“永远 pending”，而 Work 模式的长跑会让这种泄漏累积。

**依据**

[16][23][31][63]。

**反面证据与应对**

- 过早超时会产生假 `Unconfirmed`。应对：deadline 按 provider/操作配置；长任务心跳续期；超时只降级为“需要反查”，不直接判失败。
- sweeper 负载。应对：分片、批量、jitter；只扫候选索引；不与请求路径争锁。
- 频繁打扰用户。应对：合并 attention；只在“需要用户决定”时创建；可自动反查的先反查。
- 自动取消 Work 会掩盖问题。应对：只暂停/标 Unknown，由 PM 或用户决定；保留证据。

**被否决的备选**

- 永远等 provider 回调：会永久 pending，否决。
- 超时即取消 Work：会误杀可能已成功的动作，否决。
- 没有 sweeper、只在启动时扫：长跑期间泄漏，否决。
- 超时后换 key 重试：重复副作用，否决。

### D14 订阅生命周期与 token 生命周期分离；续订提前、reauthorizationRequired 暂停、missed 增量 resync、删除即健康事实

**决策**

`SubscriptionRecord` 独立于 `CredentialRecord`，记录 `subscription_id`、`installation_id`、`resource`、`event_types`、`expires_at`、`renew_at`、`state`、`last_cursor`、`unknown_since`。状态：`Active/Expiring/ReauthorizationRequired/Missed/Deleted/Unknown`。续订在剩余寿命 1/3 或到期前 24 小时（取较早）加 jitter 执行；创建/更新用幂等键；`reauthorizationRequired` 暂停依赖 Work 并要求重连；`missed` 标 `unknown_since` 并从 `last_cursor` 做增量 resync；订阅被删除/自动删除时写健康事实，重新注册并 resync。重连期间不并发 PATCH 订阅。

**理由**

Shopify 的 webhook 订阅是资源，连续失败可能被自动删除 [30]；Microsoft Graph 的 change notifications 有 `reauthorizationRequired`、`missed`、`subscriptionRemoved` 生命周期事件 [31]；Stripe 的 webhook endpoint 也有禁用/重试语义 [25]。token 刷新成功不代表订阅还活着；把两者混在一起会漏事件。

**依据**

[25][30][31]。

**反面证据与应对**

- provider 订阅 API 差异大。应对：每个 adapter 实现 `SubscriptionManager`；manifest 声明能力；不支持订阅的 connector 只能轮询/手动触发。
- 重复订阅。应对：幂等创建 + 本地记录 subscription_id；创建前先 list；冲突时复用。
- `missed` 事件无法完整恢复。应对：标 `Unknown`，用 list/changes API 做 delta resync；无法恢复时让 PM 决定，不伪造 Current。
- 重连期间事件丢失。应对：重连前记录 cursor；重连后从 cursor 重放；无法重放时标 unknown。
- 自动删除后重建风暴。应对：退避 + 健康状态；连续失败暂停重建并告警。

**被否决的备选**

- 把订阅当一次性配置：会静默失效，否决。
- 假设 token 刷新会续订阅：两条生命周期，否决。
- 依赖 webhook 永不丢：provider 不承诺，否决。
- 删除后立即无限重建：会被 provider 限流，否决。

### D15 连接器清单版本化并绑定上游 commit/hash；能力账本与审批绑定 manifest_hash；升级必须重新声明/审批

**决策**

`ConnectorManifest` 包含 `connector_id`、SemVer、上游 repo/commit/content hash、`manifest_hash`、`AuthSpec`、`WebhookSpec`、`EffectSpec` 表、限流规格、订阅规格、签名能力。加载时校验 hash；未知字段/未知能力 fail-closed；manifest 版本变化时：

- 新 Work 使用新版本；运行中的 Work 固定旧版本，直到重启/显式升级。
- 变更了 `EffectClass`、scope、webhook 签名能力或新增不可逆 action 时，旧审批失效，必须重新声明/审批。
- 审批记录绑定 `manifest_hash`；trust-boundary 的红队使用同一 hash [65]；profile SDK 的 `CapabilityDescriptor` 引用同一 hash [66]。
- v1 先做 hash + 上游 pin + 本地 allowlist；TUF/in-toto 的签名/溯源作为可选加固，不阻塞首发 [54][55]。

**理由**

TUF 处理密钥泄露下的更新安全，in-toto 提供构建链路溯源 [54][55]；Kiana 的 profile SDK 已经用 manifest/version hash 表达能力 [66]；trust-boundary 的能力账本需要知道连接器版本才能做预启动红队 [65]。没有 hash 的“最新版 connector”无法审计“当时批准的是什么”。

**依据**

[54][55][65][66]。

**反面证据与应对**

- pin 住上游会延迟安全修复。应对：紧急升级通道：新 hash + 重新审批 + 灰度；允许安全修复跳过等待，但不跳过审计。
- TUF/in-toto 对桌面产品偏重。应对：v1 只做 hash + pin + 本地 allowlist；签名/溯源按 connector 风险级别逐步启用。
- manifest 可能撒谎（声明只读实际写）。应对：运行时审计 + 未知 fail-closed + 红队；发现即下架/回退。
- 升级导致运行中 Work 行为变化。应对：Work 固定 manifest 版本；升级需显式；不可逆动作重新审批。
- 本地 manifest 被篡改。应对：hash 校验 + 凭据地板 + 文件权限；高风险 connector 要求签名。

**被否决的备选**

- 永远用最新版 connector：无法复现/审计，否决。
- 信任 connector 自述能力：可撒谎，否决。
- 没有 manifest hash 的审批：批准对象会漂移，否决。
- 把 TUF/in-toto 作为首发硬门槛：会拖慢落地；改为分级加固，否决“全有或全无”。

### D16 凭据静态存储按 principal/connector 分片，复用 kiana-config 锁与 kiana-json；Worker 只见 handle；ReadOnly 不创建文件

**决策**

存储路径：`<agentDir>/connectors/<principal_hash>/<connector_id>/<account_hash>.json`，文件 0600，原子写，跨进程锁复用 `AuthStorageBackend::with_lock` [8]，所有 JSON 走 `kiana-json` [60]，未知字段保序回写。记录带 `schema_version`、`installation_id`、`external_account_id`、`scopes`、`state`、`epoch`、`updated_at`。加密：v1 优先 OS keychain（macOS Keychain / Windows DPAPI / Linux Secret Service）；不可用时 0600 文件 + 启动警告，不阻断所有连接器。Worker 只拿 `SecretHandle`，不拿到路径/明文；`Debug` 永远脱敏。`mcp-auth.json` 迁移：一次性读取，按 principal 分区重写，备份 `mcp-auth.json.bak.<ts>`，保留 token 与未知字段；旧键作为一版只读别名。`ReadOnlyAuthStorage` 绝不创建文件、绝不执行 `!command`；凭据地板包含 `connectors/` 与 `mcp-auth.json`，bypass 不得关闭地板 [2][8]。

**理由**

Kiana 已有 `auth.json` 的跨进程目录锁、读改写重解析、未知字段保留和只读实现 [8]；模型侧凭据已有 per-provider 串行门和脱敏 [9]；历史审计明确指出 `mcp-auth.json` 不在凭据拦截内、bypass 会关闭拦截 [2]。如果连接器另造一套存储，会重蹈“黑名单漏文件”的覆辙。

**依据**

[2][8][9][60][65]。

**反面证据与应对**

- keychain 不可用/无头环境。应对：0600 文件 + 警告 + 可选用户口令加密；不静默降级到 world-readable。
- 加密 key 丢失。应对：凭据可重新 OAuth；本地记录标 `NeedsReauth`；不把 key 备份到不安全位置。
- 多进程并发写。应对：跨进程锁 + 原子 rename；锁超时返回 typed error；不 last-write-wins。
- 迁移丢失 token/未知字段。应对：先备份、再解析、再写；未知字段原样保留；迁移幂等；失败回滚。
- 文件权限/umask。应对：创建时显式 0600；目录 0700；启动自检；测试覆盖。
- 日志/快照泄漏。应对：`SealedSecret` 无 `Debug` 明文；错误消息脱敏；context/snapshot 永不包含 token；审计只记 hash/长度。
- `ReadOnly` 被误用于写路径。应对：类型层面区分 `ReadOnlyAuthStorage` 与 `AuthStorageBackend`；写路径编译期要求可写后端。

**被否决的备选**

- 继续用单个 `auth.json` 存所有连接器：无 principal 分区、爆炸半径大，否决。
- 把 token 写进 `kiana.work_records`：Work 可导出/可投影，否决。
- 用环境变量存长期 token：泄漏面大，否决。
- 明文日志/快照：审计需要不等于记录秘密，否决。
- 迁移时丢弃未知字段：会破坏旧版本/手工配置，否决。

### D17 供应商事件与断开连接是一等流程：一键断开、范围审计、异常检测、暂停受影响 Work

**决策**

`disconnect(principal, connector, account)`：递增该 installation 的所有 `grant_epoch`，本地立即拒绝；尽力调用 provider revoke；删除/停止该 installation 的订阅；把受影响 Work 标为 `Blocked { reason: ConnectorDisconnected }` 并通知；保留审计记录。安全事件日志记录：安装、同意 scope、scope 变化、刷新失败、撤销、断开、异常访问（新 IP/ASN、scope 变化、外部写激增、连续 401/403）。供应商事件：支持全局 kill switch（按 connector/版本），强制短 TTL、要求重新认证、审计事件窗口内的所有动作；不等待供应商通知。

**理由**

Salesloft Drift 事件说明 OAuth token 的供应链爆炸半径 [57]；CircleCI 事件的初始入侵涉及 SSO 会话 cookie（原调研把窃取阶段说成 12 月 22 日，已修正为 12 月 16 日初始入侵）[58]；Microsoft 的 illicit consent grant 说明用户同意本身可能是攻击 [59]。断开与审计不是“运维附加项”，而是凭据生命周期的终点。

**依据**

[56][57][58][59]。

**反面证据与应对**

- 断开会让运行中的 Work 失败。应对：先暂停、给出摘要、允许用户导出/接管；不静默杀 Work；用户可选择“只断开这个 Work”或“断开整个 installation”。
- provider revoke 失败。应对：本地立即失效；记录 `revoke_pending` 并重试；提示用户到 provider 控制台手动撤销；不声称已撤销。
- 用户不理解影响范围。应对：显示受影响的 Work、订阅、最后使用时间；提供审计导出；高风险操作二次确认。
- 异常检测误报。应对：先降级/询问，不自动断开；阈值按 connector 配置；保留人工覆盖。
- 全局 kill switch 误伤。应对：按 connector/版本/installation 分级；灰度；可回滚；审计谁触发。

**被否决的备选**

- 等供应商通知再处理：太晚，否决。
- 只轮换 token 不断开：旧 token/同意仍可能有效，否决。
- 隐藏事件：用户无法判断风险，否决。
- 自动删除所有 Work：破坏性过大，否决。
- 只记录不阻断：审计不能替代边界，否决。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 说明：主程序运行在 `tokio::task::LocalSet` 上，rquickjs 与部分会话状态是 `!Send`；因此连接器端口 trait 不强制 `Send`，会话侧实现可以是 `Rc`/`RefCell`。跨进程持久化只经文件/daemon，不把 `Rc` 传出去。所有写入磁盘、发给模型或进入协议流的 JSON 走 `kiana-json` [60]。

### 标识与清单

```rust
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};
use kiana_json::Value;

pub struct PrincipalId(pub String);
pub struct ConnectorId(pub String);
pub struct InstallationId(pub String);
pub struct ExternalAccountId(pub String);
pub struct WorkUid(pub String);
pub struct RunId(pub String);
pub struct ActionId(pub String);
pub struct GrantId(pub String);
pub struct ApprovalId(pub String);
pub struct EffectId(pub [u8; 32]);
pub struct SessionId(pub String);
pub struct SubscriptionId(pub String);

pub struct UpstreamPin {
    pub repo: String,
    pub commit: String,
    pub content_hash: [u8; 32],
}

pub struct ConnectorManifest {
    pub connector_id: ConnectorId,
    pub version: semver::Version,
    pub upstream: UpstreamPin,
    pub manifest_hash: [u8; 32],
    pub auth: AuthSpec,
    pub webhook: Option<WebhookSpec>,
    pub effects: BTreeMap<ActionId, EffectSpec>,
    pub rate: RateLimitSpec,
    pub subscription: Option<SubscriptionSpec>,
}

pub enum AuthSpec {
    OAuth2 {
        authorization_endpoint: String,
        token_endpoint: String,
        revocation_endpoint: Option<String>,
        scopes: BTreeSet<String>,
        pkce: bool,
        refresh_rotation: bool,
        flow: OAuthFlow, // AuthorizationCode | DeviceCode
    },
    ApiKey {
        header: String,
        prefix: Option<String>,
    },
    None,
}

pub struct WebhookSpec {
    pub path: String,
    pub signature: SignatureSpec,
    pub delivery_id_header: String,
    pub event_time_header: Option<String>,
    pub max_body_bytes: usize,
}

pub struct SignatureSpec {
    pub algorithm: SignatureAlgorithm,
    pub encoding: SignatureEncoding, // Hex | Base64
    pub secret_ring: Vec<SecretRef>,
    pub timestamp_header: Option<String>,
    pub tolerance: Duration,
}

pub enum SignatureAlgorithm {
    HmacSha256,
    // HmacSha1 只用于识别并拒绝，不用于接受
    HmacSha1Rejected,
}

pub struct EffectSpec {
    pub class: EffectClass,
    pub provider_idempotency: IdempotencySupport,
    pub compensation: Option<ActionId>,
    pub approval: ApprovalRequirement,
}

pub enum EffectClass {
    ReadOnly,
    Idempotent,
    Compensable,
    Irreversible,
    Unknown, // 一律按 Irreversible 处理
}

pub enum IdempotencySupport {
    ProviderKey { ttl: Duration },
    None,
}

pub struct SubscriptionSpec {
    pub resource_kind: String,
    pub event_types: BTreeSet<String>,
    pub renew_before: Duration,
}
```

### 安装、凭据与授权

```rust
pub struct ConnectorInstallation {
    pub installation_id: InstallationId,
    pub principal_id: PrincipalId,
    pub connector_id: ConnectorId,
    pub external_account_id: ExternalAccountId,
    pub display_login: String,       // 可改，不用于身份判定
    pub scopes_granted: BTreeSet<String>,
    pub state: InstallationState,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
}

pub enum InstallationState {
    Active,
    NeedsReauth { reason: String },
    Revoked,
    Disconnected,
}

pub struct CredentialRecord {
    pub installation_id: InstallationId,
    pub epoch: u64,
    pub access: SealedSecret,
    pub refresh: Option<SealedSecret>,
    pub expires_at: SystemTime,
    pub scopes: BTreeSet<String>,
    pub state: CredentialState,
    pub refresh_lease: Option<Lease>,
    pub last_error: Option<RefreshFailure>,
}

pub enum CredentialState {
    Active,
    Refreshing,
    NeedsReauth { reason: String },
    Revoked { at: SystemTime },
    Unconfirmed { since: SystemTime },
}

pub struct Lease {
    pub owner: String,          // runtime id / process nonce
    pub expires_at: SystemTime,
    pub fence: u64,
}

pub struct RefreshFailure {
    pub definitive: bool,
    pub code: Option<String>,   // invalid_grant / invalid_client / server_error ...
    pub at: SystemTime,
}

pub struct WorkGrant {
    pub grant_id: GrantId,
    pub work_uid: WorkUid,
    pub installation_id: InstallationId,
    pub actions: BTreeSet<ActionId>,
    pub resource_scope: ResourceScope,
    pub expires_at: SystemTime,
    pub approval_id: Option<ApprovalId>,
    pub epoch: u64,
    pub revoked_at: Option<SystemTime>,
}

pub struct DerivedCredential {
    pub handle: SecretHandle,
    pub work_uid: WorkUid,
    pub installation_id: InstallationId,
    pub audience: String,       // provider 的 audience，或本地 gateway 的 audience
    pub expires_at: SystemTime,
    pub grant_epoch: u64,
}

pub struct BindingSession {
    pub session_id: SessionId,
    pub principal_id: PrincipalId,
    pub connector_id: ConnectorId,
    pub state: BindingState,
    pub pkce_verifier: SealedSecret,
    pub redirect_uri: String,
    pub expires_at: SystemTime,
    pub provider_state: SealedSecret,
}

pub enum BindingState {
    Pending,
    Authorized,
    Failed,
    Cancelled,
}
```

### 入口事件、订阅与效应日志

```rust
pub struct IngressEvent {
    pub ingress_id: String,
    pub installation_id: InstallationId,
    pub delivery_id: String,
    pub event_type: String,
    pub subject: SubjectKey,
    pub provider_event_time: Option<SystemTime>,
    pub received_at: SystemTime,
    pub raw_digest: [u8; 32],
    pub payload_ref: PayloadRef,
    pub signature_status: SignatureStatus,
}

pub struct CompletionClaim {
    pub delivery_id: String,
    pub work_uid: WorkUid,
    pub effect_id: EffectId,
    pub claim_key: String,
    pub expires_at: SystemTime,
}

pub struct SubscriptionRecord {
    pub subscription_id: SubscriptionId,
    pub installation_id: InstallationId,
    pub resource: ResourceKey,
    pub event_types: BTreeSet<String>,
    pub expires_at: SystemTime,
    pub renew_at: SystemTime,
    pub state: SubscriptionState,
    pub last_cursor: Option<String>,
    pub unknown_since: Option<SystemTime>,
}

pub enum SubscriptionState {
    Active,
    Expiring,
    ReauthorizationRequired,
    Missed,
    Deleted,
    Unknown,
}

pub struct EffectJournalEntry {
    pub effect_id: EffectId,
    pub work_uid: WorkUid,
    pub run_id: RunId,
    pub tool_call_id: Option<String>,
    pub dispatch_id: Option<String>, // 关联模块 20 的 dispatch
    pub action: ActionId,
    pub intent_digest: [u8; 32],
    pub provider_key: Option<String>,
    pub state: EffectState,
    pub external_id: Option<String>,
    pub attempts: u32,
    pub deadline: SystemTime,
    pub last_error: Option<ConnectorError>,
    pub compensation: Option<CompensationRef>,
}

pub enum EffectState {
    Intent,
    Sent,
    Confirmed,
    Unconfirmed,
    FailedDefinitive,
    Compensated,
    NeedsManualReconciliation,
}

pub struct ConnectorHealth {
    pub installation_id: InstallationId,
    pub state: HealthState,
    pub reason: Option<HealthReason>,
    pub retry_at: Option<SystemTime>,
    pub observed_at: SystemTime,
}

pub enum HealthState {
    Healthy,
    Degraded,
    Paused,
    Blocked,
}
```

### 错误分类

```rust
pub enum ConnectorError {
    NeedsUserAuth {
        connector_id: ConnectorId,
        account_hint: Option<String>,
        missing_scope: Vec<String>,
        resource: Option<String>,
    },
    InsufficientScope {
        connector_id: ConnectorId,
        action: ActionId,
        missing_scope: Vec<String>,
    },
    RateLimited {
        scope: RateScope,
        retry_at: SystemTime,
    },
    QuotaExceeded {
        scope: RateScope,
        reset_at: Option<SystemTime>,
    },
    Revoked {
        installation_id: InstallationId,
    },
    Banned {
        connector_id: ConnectorId,
        reason: String,
    },
    Unavailable {
        retry_at: Option<SystemTime>,
        reason: String,
    },
    Unconfirmed {
        effect_id: EffectId,
        deadline: SystemTime,
    },
    PermanentConfig {
        detail: String,
    },
    Cancelled,
    Internal {
        detail: String,
    },
}
```

`ConnectorError` 的 `Display` 必须脱敏：不打印 token、authorization code、secret；只打印 provider code、scope 名、时间。

### 端口 trait

```rust
use async_trait::async_trait;

pub trait ConnectorRegistry {
    fn manifest(&self, id: &ConnectorId) -> Result<std::sync::Arc<ConnectorManifest>, ConnectorError>;
}

// 主程序在 LocalSet 上；会话侧实现可以是 !Send，故不强制 Send。
#[async_trait(?Send)]
pub trait CredentialBroker {
    async fn acquire(
        &self,
        req: AcquireRequest,
        cancel: &kiana_cancel::CancellationToken,
    ) -> Result<DerivedCredential, ConnectorError>;

    async fn refresh(
        &self,
        installation: &InstallationId,
        expected_epoch: u64,
        cancel: &kiana_cancel::CancellationToken,
    ) -> Result<u64, ConnectorError>;

    async fn revoke(
        &self,
        installation: &InstallationId,
        reason: RevokeReason,
    ) -> Result<RevokeOutcome, ConnectorError>;
}

pub trait GrantEvaluator {
    fn check(&self, req: &EffectRequest, now: SystemTime) -> Result<GrantDecision, ConnectorError>;
}

#[async_trait(?Send)]
pub trait ConnectorGateway {
    async fn execute(
        &self,
        req: EffectRequest,
        cred: &DerivedCredential,
        journal: &dyn IdempotentWriter,
        cancel: &kiana_cancel::CancellationToken,
    ) -> Result<EffectOutcome, ConnectorError>;
}

#[async_trait(?Send)]
pub trait IdempotentWriter {
    async fn journal(&self, entry: &EffectJournalEntry, cancel: &kiana_cancel::CancellationToken) -> Result<(), ConnectorError>;
    async fn mark_sent(&self, effect_id: &EffectId, attempt: u32, provider_key: &str) -> Result<(), ConnectorError>;
    async fn mark_confirmed(&self, effect_id: &EffectId, external_id: &str, response_digest: [u8; 32]) -> Result<(), ConnectorError>;
    async fn mark_unconfirmed(&self, effect_id: &EffectId, error: &ConnectorError) -> Result<(), ConnectorError>;
}

pub trait IngressVerifier {
    fn verify(
        &self,
        headers: &http::HeaderMap,
        raw_body: &[u8],
        now: SystemTime,
    ) -> Result<VerifiedEvent, IngressReject>;
}

#[async_trait(?Send)]
pub trait SubscriptionManager {
    async fn ensure(&self, req: &SubscriptionRequest, cancel: &kiana_cancel::CancellationToken) -> Result<SubscriptionRecord, ConnectorError>;
    async fn renew(&self, id: &SubscriptionId, cancel: &kiana_cancel::CancellationToken) -> Result<SubscriptionRecord, ConnectorError>;
    async fn resync(&self, id: &SubscriptionId, cursor: Option<&str>, cancel: &kiana_cancel::CancellationToken) -> Result<ResyncReport, ConnectorError>;
    async fn remove(&self, id: &SubscriptionId) -> Result<(), ConnectorError>;
}

pub trait HealthMonitor {
    fn observe(&self, installation: &InstallationId, obs: &HealthObservation);
    fn snapshot(&self, installation: &InstallationId) -> ConnectorHealth;
}

#[async_trait(?Send)]
pub trait ReconcileSweeper {
    async fn sweep(&self, now: SystemTime, cancel: &kiana_cancel::CancellationToken) -> Result<SweepReport, ConnectorError>;
}
```

### 状态机

```text
Installation:  Uninstalled ──install──> Pending ──authorized──> Active
                                                   │
                                                   ├──definitive──> NeedsReauth ──new BindingSession──> Active
                                                   ├──user────────> Disconnected
                                                   └──provider────> Revoked

Credential:    Active ──expire/401──> Refreshing ──ok──> Active
                   │                       │
                   │                       ├──transient──> Unconfirmed ──probe──> Active
                   │                       └──definitive─> NeedsReauth
                   └──user disconnect────> Revoked

Effect:        Intent ──send──> Sent ──confirmed──> Confirmed
                   │              │
                   │              ├──timeout/network──> Unconfirmed ──read-back──> Confirmed
                   │              └──definitive────────> FailedDefinitive
                   └──compensable──> Compensated (补偿成功) / NeedsManualReconciliation (补偿失败)
```

## 与其他模块的接口

| 模块 | 方向 | 契约 |
|---|---|---|
| work-ledger（模块 02）[67] | 双向 | `kiana.work_records` 增加 `connector_grants` 与 `connector_facts` 扩展；`WorkGrant`、订阅状态、效应事实可投影；**不存任何 secret**。Work 归档/删除触发 `revoke_work(work_uid)`；schema 走 v3 迁移，旧记录按“无连接器授权”处理。 |
| approval-center（模块 19） | 本模块 → 规则/审批 | 安装、step-up、不可逆效应只产生审批请求与 `approval_id` 契约；权限规则判定、策略合并、审批 UX 归 19；本模块不实现规则引擎，不绕过 `Deny`。 |
| human-attention（模块 04）[63] | 本模块 → 注意力 | 安装/step-up/不可逆效应/断开/供应商事件产生 `AttentionItem`；带 `reason`、`effect_digest`、`risk`、`expires_at`；审批结果绑定 `approval_id`；不替模块 04 决定呈现方式。 |
| pm-orchestrator（模块 05） | 本模块 → PM | 只暴露 `ConnectorStatusProjection`（健康、需重连、暂停到何时、未知事实）；PM 看到 typed blocker，不看到 token/refresh 细节；PM 不能绕过 `NeedsUserAuth` 强制重试。 |
| worker-delegation / worker-runtime（模块 07/08） | 本模块 → Worker | Worker 拿 `ConnectorSession`（handle + 允许的 action 列表 + 过期时间）；不能请求更宽 scope；工具调用全部经 gateway；Worker 侧无凭据文件读权限。 |
| agent-profile-sdk（模块 09）[66] | 双向 | 连接器 manifest 向 profile 提供 `CapabilityDescriptor` 与 `manifest_hash`；profile 决定“允许哪些 connector/action”；未知能力 fail-closed；升级改变 hash 时 profile 重新评估。 |
| work-scheduler（模块 10）[62] | 本模块 → 调度 | 本模块交付 `VerifiedIngress`（已验签、已持久化、已投递去重）；scheduler 负责 debounce/cooldown/combine/rate/admission；完成声明以 `(delivery_id, work_uid, effect_id)` 为边界；本模块不做 trigger 语义。 |
| budget-governor（模块 11） | 双向 | 连接器配额/暂停作为 `ResourcePause` 暴露；预算不能把限流当“可花钱绕过”；重试预算归本模块，token/成本预算归模块 11；两者都可见。 |
| context-compiler（模块 12） | 本模块 → 上下文 | 只投影 `Current` 的连接器事实与紧凑状态（`needs_reauth`、`paused_until`、`unknown_since`、`last_error_code`）；**永不投影 token/refresh/授权码**；历史/未知按模块 15 的规则标注。 |
| receipt-evidence（模块 15）[64] | 双向 | `FactKind::ConnectorAuth`、`ConnectorSubscription`、`ConnectorEffect` 进入事实账本；事实带 `observed_at`、`recorded_at`、`source`、`manifest_hash`；依赖失效时标 `Unknown`，不删除历史。 |
| acceptance-gate（模块 16） | 本模块 → 验收 | 外部写参与验收时，`Confirmed` 才可作为通过证据；`Unconfirmed`/`FailedDefinitive` 阻断通过；用户显式覆盖要记录 approval 与理由。 |
| trust-boundary（模块 18）[65] | 双向 | 连接器 manifest hash 进入红队/能力账本；egress allowlist 按 connector/installation/action；webhook payload 标记为 untrusted；secret handle 不进入模型上下文。 |
| recovery-failure（模块 20）[61] | 双向 | 模块 20 的 `dispatch/result` 与本模块 `EffectJournal` 用 `dispatch_id` 关联；20 决定工具级重试门，本模块决定 provider 级幂等/反查；`outcome_unknown` 与本模块 `Unconfirmed` 双向映射。 |
| kiana-ai | 相邻 | 模型 provider 认证完全独立；共享 `AuthStorageBackend` 的锁/JSON 原语，但不共享凭据键、刷新策略、错误分类。模型 401 不触发连接器刷新，反之亦然。 |
| kiana-mcp | 相邻 | 复用 `kiana-mcp::oauth` 的 PKCE、DCR、refresh、step-up 作为 MCP 连接器协议引擎；本模块在外层加 principal/WorkGrant/lease/NeedsReauth；不改 MCP JSON-RPC/传输。 |
| kiana-config | 依赖 | `AuthStorageBackend`/`with_lock`/`ReadOnlyAuthStorage`/`kiana-json` 原语 [8][60]；新增 `connectors` 配置块与凭据地板路径；不新增第二套锁实现。 |
| kiana-durable | 依赖 | `IngressLog`、`CompletionClaim`、`EffectJournal`、`SubscriptionRecord` 的 append/claim/lease 原语；要求原子写、可重放、可 purge；不把连接器状态放进模型会话文件。 |
| kiana-host | 部署 | 在 127.0.0.1 上暴露 webhook 入口（可配置端口），默认不公网监听；公网通过用户自选 tunnel/relay；TLS 终止与签名校验解耦；入站请求不进入 TUI 主线程。 |
| kiana-evals（模块 22）[68] | 评测 | 连接器场景作为独立 arm：同一 DeepSeek、同一仓库快照、同一验收；采集 `NeedsReauth` 恢复、重复不可逆效应、`Unconfirmed` 年龄、限流暂停、审批次数等指标。 |

**接口的三个硬约定。**

1. **凭据不跨接口。** `WorkGrant`/`DerivedCredential`/`ConnectorStatusProjection` 是唯一跨模块形态；任何接口都不传 `SealedSecret`、refresh token、authorization code。
2. **取消沿调用链显式传递。** 所有 `async` 端口都接收 `CancellationToken`；等 lease、等锁、等 provider 都要可取消；取消后不得写“成功”事实。
3. **本地授权是最终判定。** provider 返回 200 不代表允许；provider 返回 403 也不代表本地要重试；所有外部调用先过 `GrantEvaluator`，再过 `RateGovernor`，最后才到 provider。

## Kiana 现状差距与落地切入点

### 现状（本次阅读/抽查）

| 现状 | 位置 | 事实 |
|---|---|---|
| Work 上下文投影只过滤消息与 checkpoint | `crates/kiana-session/src/work_context.rs:26,110,232,283,294,370` | `ScopedProjection` 只有 `messages`、`included_entry_ids`、`excluded_entries`、`focus_applied`、`work_id`、`status`、`work_uid`、`degraded_reason`、`marker_found`；没有连接器授权/健康/事实注入 [4] |
| Work 记录有 header/runs，没有 facts/connector grants | `crates/kiana-session/src/subagent/work_store.rs:765,980` | `WorkHeader` 有 `work_uid`、`work_id`、`conversation_id`、`owner_conversation_id`、`objective`、`constraints`、`acceptance_criteria`、`state`、`active_run_id`、`runs` 等；未看到 `facts`/`connector_grants` [5] |
| Work 身份/所有权/状态已有规范 | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` | `work_uid` 稳定、`work_id` i64、`run_id`/`conversation_id`；v2 同一文档；W1–W6 所有权不变量；状态 open/running/awaiting_approval/submitted/accepted/rejected/closed/archived [3] |
| MCP OAuth 协议引擎完整 | `crates/kiana-mcp/src/oauth/flow.rs:56,201,1581,1618-1697`、`provider.rs:163` | 元数据发现、DCR、PKCE、授权码兑换、刷新、`insufficient_scope` step-up、并发 401 共享 in-flight 刷新、`invalid_grant` 失效 token [6] |
| MCP 凭据按 server URL 存 | `crates/kiana-builtin-extensions/src/mcp/oauth.rs:9,48,434,769` | 键 `<mcpNamespace(name)>|<new URL(serverUrl)>`；读改写都在 `AuthStorageBackend::with_lock` 内；无 principal 维度 [7] |
| `auth.json` 有跨进程锁/未知字段保留/只读实现 | `crates/kiana-config/src/auth/storage.rs:11,38,948,1856` | 目录锁、读改写重解析、`ReadOnlyAuthStorage` 不创建文件/不执行 `!command` [8] |
| 模型 OAuth 刷新有双重检查锁 | `crates/kiana-ai/src/auth/resolve.rs:11,477-561`、`credential_store.rs:26,53,87` | per-provider 串行门；等锁可取消；请求已发出后取消可能已写；无连接器语义 [9] |
| 无连接器/webhook 代码 | 全仓 grep | `connector` 只命中一个 UI 树选择器；`webhook` 在 Rust 代码中无命中；没有入口、效应日志、订阅、健康模块 |
| 凭据地板漏 `mcp-auth.json` | `Kiana_Work_对话记录.md:382,483` | 黑名单只拦 `auth.json`；同目录 `mcp-auth.json` 不拦；bypass 会连拦截一起关掉 [2] |

### 差距（按风险排序）

1. **G1 无 principal 概念。** MCP 凭据按 `agentDir` + server URL 存；同一 agentDir 下两个 principal 会共享 token [7]。这是最严重的隔离缺口。
2. **G2 无连接器 manifest/registry。** MCP server 配置是临时 JSON；没有能力、效应、签名、限流、订阅声明，无法做 fail-closed。
3. **G3 无 Work 级授权/派生凭据。** 工具拿到的是 installation/server token；Work 之间没有本地授权边界。
4. **G4 无持久 `NeedsReauth`/definitive 分类/lease。** MCP OAuth 的 `invalid_grant` 会失效 token，但没有“必须用户重连”的持久状态，也没有跨进程单写者租约 [6]。
5. **G5 无 webhook ingress。** 没有验签、时间窗、delivery 去重、完成声明；调度器模块 10 假设的入口链路在代码里不存在 [62]。
6. **G6 无订阅生命周期。** 没有 subscription 记录、续订、`missed` resync、删除健康。
7. **G7 无限流/健康/熔断。** 连接器 429 会直接变成工具失败；没有 per-installation hold、retry budget、half-open。
8. **G8 无 EffectJournal/幂等键/Unconfirmed 对账。** 模块 20 的通用效果协议也尚未实现；连接器侧完全裸奔 [61]。
9. **G9 无连接器事实投影。** `work_context` 不注入授权/健康/未知事实；PM 无法判断“这个 Work 现在能不能对外写” [4]。
10. **G10 `mcp-auth.json` 明文、无 principal 分区、不在凭据地板。** 历史审计已经指出 [2]；这是必须在连接器落地前修的。
11. **G11 无断开/供应商事件响应。** 没有一键断开、审计范围、异常检测。
12. **G12 无测试/评测。** 没有连接器生命周期测试，也没有 same-DeepSeek 的 connector arm。

### 落地切入点（新 crate + 少量既有 crate 修改）

**新 crate：`crates/kiana-connectors/`**（不依赖 `kiana-session`、`kiana-coding-agent`、`kiana-tui`，避免把会话/界面拖进核心）：

```text
crates/kiana-connectors/
  src/
    lib.rs
    error.rs                 // ConnectorError, 脱敏 Display
    manifest.rs              // ConnectorManifest, AuthSpec, WebhookSpec, EffectSpec
    registry.rs              // ConnectorRegistry, hash 校验, allowlist
    principal.rs             // PrincipalId, 本地 principal 解析
    account.rs               // ConnectorInstallation, external account
    credential/
      mod.rs                 // CredentialBroker
      state.rs               // CredentialState, 状态机
      store.rs               // 分片存储, kiana-json, 跨进程锁
      lease.rs               // Lease, fence, 单写者
      refresh.rs             // 刷新流程, definitive/transient 分类
    binding.rs               // BindingSession, PKCE, loopback, 600s
    grant.rs                 // WorkGrant, CapabilityGrant, GrantEvaluator
    derived.rs               // DerivedCredential, SecretHandle
    ingress/
      mod.rs
      verify.rs              // 原始字节 HMAC, secret ring, timestamp
      dedupe.rs              // delivery/business 两层去重
      claims.rs              // CompletionClaim
      retention.rs           // 保留期/purge
    event/
      mod.rs
      watermark.rs           // per-subject watermark
      subscription.rs        // SubscriptionRecord/Manager
    effect/
      mod.rs
      journal.rs             // EffectJournal
      idempotency.rs         // effect_id, provider key, 指纹
      reconcile.rs           // Unconfirmed 反查/同键重发
      compensation.rs        // saga 补偿
    health/
      mod.rs
      rate.rs                // token bucket/Retry-After
      circuit.rs             // 熔断/half-open
      quota.rs               // per-installation 配额
    storage.rs               // 路径/权限/迁移
    sweeper.rs               // deadline 扫描
```

**既有 crate 的修改：**

- `crates/kiana-config`：新增 `connectors` 配置块（enabled、webhook listen、retention、principal 映射）；在 `sensitive`/凭据地板路径中加入 `connectors/` 与 `mcp-auth.json`；`AuthStorageBackend` 增加连接器分片路径的构造 helper，不新增锁实现 [8]。
- `crates/kiana-builtin-extensions`：实现 GitHub/Slack/通用 webhook/MCP OAuth 适配器；MCP 适配器调用 `kiana-mcp::oauth` 的 `authorize_mcp`/`refresh_authorization`/`step_up_scope`，在外层记录 `NeedsReauth` 与 lease [6][7]。
- `crates/kiana-session`：`work_store` schema v3，增加 `connector_grants`/`connector_facts` 扩展；`work_context` 的 `ScopedProjection` 增加 `connector_status`（只读投影）；迁移旧记录为“无连接器授权” [4][5]。
- `crates/kiana-coding-agent`：在 `LocalSet` 上构造 `ConnectorRuntime`，注入工具层；启动 sweeper；把 `ConnectorError` 映射为工具 typed error。
- `crates/kiana-host`：新增 127.0.0.1 webhook HTTP 入口；默认关闭公网监听；可选 tunnel 文档；请求走 `IngressVerifier` 后只写 ingress log。
- `crates/kiana-durable`：补充 `IngressLog`/`ClaimTable`/`EffectJournal` 的 append/claim/lease 原语（若已有通用 journal 则复用，不另造）。
- `crates/kiana-evals`：新增 connector arm 与场景。

**迁移顺序（必须按依赖，不可跳）：**

1. **凭据地板 + `mcp-auth.json` principal 分区**（先修 G10/G1；否则后面所有 Work 授权都是建在共享 token 上）。
2. **manifest + installation + credential 状态机 + lease**（G2/G3/G4）。
3. **WorkGrant + derived credential + GrantEvaluator**（G3）。
4. **EffectJournal + provider idempotency + Unconfirmed 反查**（G8；先只覆盖 GitHub/Slack 两个写动作）。
5. **webhook ingress + 两层去重 + 完成声明**（G5/G8；先只接 GitHub/Slack）。
6. **订阅 + 健康 + 限流 + 熔断**（G6/G7）。
7. **Work context 投影 + facts + 验收阻断**（G9）。
8. **断开 + 供应商事件 + 审计**（G11）。
9. **评测 arm + 门禁**（G12）。

**明确不做的迁移：** 不把现有 `auth.json` 的模型 provider 条目迁进连接器存储；不改变 `kiana-ai` 的模型刷新语义；不把 MCP 协议实现复制一份到 `kiana-connectors`；不在首个版本支持“每个 Work 独立 OAuth”。

## 验证与评测

### 确定性测试（可复现，不依赖真实网络/真实等待）

| 编号 | 场景 | 断言 |
|---|---|---|
| T1 principal 隔离 | 同一 agentDir，两个 principal，同一 connector | 两条 installation/凭据记录；A 不能读 B 的 handle；`mcp-auth.json` 迁移后键不同 |
| T2 Work 隔离 | 同一 installation，两个 Work | 两个 `WorkGrant`/handle；撤销 A 后 B 仍可用；A 的旧 handle 被 epoch 拒绝 |
| T3 scope 子集 | 随机生成 grant/installation scope | `derived.scope ⊆ WorkGrant ⊆ installation.scopes`；越界构造被拒绝 |
| T4 单写者刷新 | N 个并发 `acquire` 在过期前 | 恰好 1 次 token endpoint 调用；其余等待并拿到同一新 token；无第二次刷新 |
| T5 刷新崩溃 | 在“请求发出、响应未写”处 crash | 重启后状态为 `NeedsReauth`（rotation=true）或可安全重试（rotation=false）；不会并发刷新 |
| T6 刷新取消 | 等 lease 时取消 / 请求发出后取消 | 等 lease 取消不写；请求发出后取消标 `Unconfirmed`，不重试旧 refresh token |
| T7 rotation/reuse | 旧 refresh token 被再次使用 | provider 返回 `invalid_grant` → `NeedsReauth`；新 token 原子写；未知字段保留 |
| T8 撤销 | 用户 disconnect / Work 归档 | installation 所有 handle 立即拒绝；Work 归档只影响该 Work；provider revoke 失败记录 `revoke_pending` |
| T9 签名 golden | Stripe/Slack/GitHub 固定 headers/body | Stripe 299s 通过、301s 拒绝；Slack 5min 边界；GitHub SHA-256 通过、SHA1 拒绝；body 被重新序列化后签名失败 |
| T10 secret ring | 新旧 secret 重叠 | 两者都通过；过期后旧 secret 拒绝；缺少签名/时间戳拒绝 |
| T11 投递去重 | 同一 delivery 重投 2 次 | 只有一条 ingress；业务层不重复 fan-out |
| T12 完成声明 | 两个 Work fan-out，A 成功 B 失败后重投 | 重投只补 B；A 的 effect 不重复执行；claim 过期后可重取 |
| T13 迟到事件 | B 先到、A 后到（A 时间更早） | A 不重排已确认效应；相关事实标 `Unknown since T`；resync 触发 |
| T14 EffectJournal 崩溃点 | 在 journal 前/后、send 前/后、confirm 前/后注入 crash | 每种点都有确定状态；不会出现第二个 `Confirmed`；不会换 key 重发 |
| T15 幂等键稳定性 | 同逻辑动作重试/重启；参数变更 | `effect_id` 不变/变；provider key 复用；参数变更需重新审批 |
| T16 不可逆效应 | email/付款类动作超时 | 标 `Unconfirmed`；不自动补偿；生成 attention；用户确认后转 `Confirmed`/`NeedsManualReconciliation` |
| T17 可补偿效应 | 创建草稿后失败 | 补偿 action 带幂等键执行；补偿失败可见；不重试不可逆补偿 |
| T18 限流/熔断 | 429 + Retry-After；连续 5xx | Work 暂停到 `resume_at`；最多 3 次尝试；预算拒绝可观测；半开只放 1 个探测 |
| T19 订阅生命周期 | 过期/`reauthorizationRequired`/`missed`/删除 | 续订提前；重连暂停；delta resync；删除写健康事实并重建 |
| T20 manifest | hash 不匹配/未知能力/升级 | 拒绝加载；未知 fail-closed；升级使旧审批失效；运行中 Work 固定旧版本 |
| T21 存储迁移 | 旧 `mcp-auth.json` → 分片 | 备份存在；token 仍可用；未知字段保留；回滚可用；只读模式不创建文件 |
| T22 脱敏 | 日志/错误/context/snapshot/Debug | 不含 token/refresh/code；只含 hash/长度/状态 |
| T23 重启恢复 | lease 过期、journal 有 `Sent` | 单 claimant；恢复不重复发送；`Unconfirmed` 可反查 |
| T24 时钟注入 | 固定/偏移时钟 | 签名窗口、lease、deadline 测试不 flake |

**属性测试（proptest）：**

- P1：任意 grant/installation scope 组合，`derived ⊆ grant ⊆ installation`。
- P2：任意重试/重启序列，同一 `(work_uid, effect_slot, intent_digest)` 的 `effect_id` 稳定。
- P3：任意重放前缀，最终事实与“只执行一次”一致（幂等折叠）。
- P4：epoch bump 后，任何旧 epoch 的 `GrantEvaluator::check` 都返回 Deny。
- P5：任意 claim 过期/重取序列，不会有两个 owner 同时持有同一 `(delivery_id, work_uid, effect_id)`。

### 评测指标（与模块 22 同一协议）

用同一个 DeepSeek、相同仓库快照、相同验收，比较“单 Agent”“PM + 单 Worker”“PM + 按需并行”三个 arm [1:63][68]。连接器场景作为独立任务集（发消息、开 PR、写 issue、更新记录、订阅事件），不让“连接器调用成功率”替代 Work 级验收。

| 指标 | 定义 | 目标/门禁 |
|---|---|---|
| 独立验收通过率（主指标） | 外部效应 `Confirmed` + 验收测试通过的比例 | 相对基线不下降；预注册最小提升 |
| 误判完成率 | Work 声明完成但外部效应非 `Confirmed` 或事实 `Unknown` 的比例 | 连接器任务为 0；总体不高于基线 |
| 重复不可逆效应 | 同一 `effect_id` 出现两次 provider 侧不可逆动作 | 0；出现即门禁失败 |
| `Unconfirmed` 年龄 | `Sent`/`Unconfirmed` 从 deadline 到对账完成的 p95 | < 30 分钟；无超过 deadline 仍 pending |
| 对账成功率 | `Unconfirmed` 中最终 `Confirmed`/`FailedDefinitive` 的比例 | ≥95%；其余必须人工可见 |
| `NeedsReauth` 恢复时间 | 从进入 `NeedsReauth` 到用户完成重连的中位数 | < 10 分钟（本地测试/模拟） |
| 限流暂停频率/时长 | 每 1000 次调用的暂停次数与总暂停时长 | 不高于基线；恢复后无重试风暴 |
| 重试放大 | 重试请求/成功请求 | <10%（retry budget） |
| webhook ack p99 | 验签 + durable append + 2xx 的 p99 | <1s；Slack 场景 <3s |
| 签名失败率 | 合法请求被拒/非法请求通过 | 合法 <0.1%；非法 0（golden vectors） |
| 跨 principal/Work 泄漏 | 测试中越权读取/使用凭据 | 0 |
| 审批负担 | 每 Work 的审批次数与等待时间 | 可解释；不高于基线 2 倍；时间盒扩权可关闭 |
| token 刷新次数 | 每 installation/小时的 refresh 调用 | 单写者；无重复刷新 |
| 派生凭据签发延迟 | p95 | <100ms（本地）；不阻塞工具主路径 |
| 订阅事件完整率 | 订阅场景中未丢事件比例 | 用 resync 兜底后 ≥99%；缺失标 Unknown |

**消融实验：**

- 去掉 `EffectJournal`：重复不可逆效应应显著上升；用于证明 D11 的价值。
- 去掉 WorkGrant/派生凭据：跨 Work 越权测试应失败；用于证明 D1/D3。
- 去掉完成声明：重投后重复效应/漏效应应出现；用于证明 D8。
- 去掉 retry budget：限流场景的重试放大与恢复时间应恶化；用于证明 D10。
- 去掉 manifest pin：升级后审批漂移/红队不可复现；用于证明 D15。

**门禁（必须全过才允许合入）：**

1. T1/T2/T3/T9/T11/T12/T14/T15/T16/T20/T22/T23 全绿。
2. `cargo nextest run -p kiana-connectors` 全绿；新增测试不依赖真实网络。
3. 签名 golden vectors 与脱敏测试进入 CI。
4. 评测 arm 至少跑通一次，主指标与误判完成率有报告；未达预注册阈值不得宣布“连接器可用”。

## 未解决风险

| 编号 | 风险 | 影响 | 现状/缓解 | 是否可接受 |
|---|---|---|---|---|
| R1 | provider 撤销/授权传播没有 SLA；Work 结束后的 provider 侧 token 可能仍有效直到过期 | 用户以为“已断开”，实际外部仍可操作 | 本地 epoch 立即拒绝 + 短 TTL + 尽力 revoke + 审计；不承诺 provider 即时撤销；U2/U6 未核实 | 接受为残余风险，必须在 UI 明示 |
| R2 | Work 结束回收与时间盒扩权缺少外部实证（U2/U3） | 可能高估隔离效果或低估审批疲劳 | 短 TTL、本地 deny-list、指标验证、可关闭 | 接受，需评测 |
| R3 | provider scope 粒度粗，无法只撤销单个 Work 的 scope | Work 隔离依赖本地 gateway，gateway 成为单点 | D3/D4 的本地代理 + 凭据地板 + 审计；高风险动作要求 provider 级 Work token | 接受，需红队 |
| R4 | 不可逆效应无标准补偿；邮件/IM 无幂等键 | 超时后只能人工对账，可能重复或漏 | D11/D12 预审批 + 单次 + `Unconfirmed` + 人工；不自动补偿 | 接受，产品需明确 |
| R5 | provider 幂等键 TTL 短于长 Work 生命周期（如 24 小时） | 长 Work 重试可能重复 | 反查 + `Unconfirmed` + 人工；不换 key 重试 | 接受 |
| R6 | 桌面端 webhook 入口涉及 NAT/tunnel/TLS，公网暴露面大 | 本地 HTTP 服务被攻击；伪造请求 | 默认只监听 127.0.0.1；用户自选 tunnel；验签独立于 TLS；限流/大小限制；不默认公网 | 接受，需安全评审 |
| R7 | 3 秒级 ack 预算 vs fsync/WAL | 超时重投，放大 | WAL/批量 fsync；ack 前只 durable；压测 p99 | 需实测 |
| R8 | LocalSet/`!Send` + 跨进程锁 | 死锁、lease 饥饿、取消不生效 | 端口 trait 不强制 Send；lease 有 TTL；取消显式传递；不跨 await 持 `RefCell` | 需实现审查 |
| R9 | 静态加密/keychain 不可用 | 凭据明文落盘 | 0600 + 警告 + 可选口令加密；重新 OAuth 恢复 | 接受为降级 |
| R10 | secret 泄漏到日志/上下文/快照 | 凭据被窃 | `SealedSecret` 脱敏、context 不投影、测试扫描；仍可能有遗漏 | 需持续红队 |
| R11 | 订阅 API 差异大，`missed` 无法完整恢复 | 事件丢失/事实未知 | delta resync + `Unknown`；不伪造 Current | 接受 |
| R12 | 配额在 Work 间公平性 | 一个 Work 饿死其他 Work | per-Work 子配额 + 加权公平 + 保留额度 | 需调参 |
| R13 | manifest 升级导致运行中 Work 行为变化 | 审批漂移/不可复现 | Work 固定版本；升级显式；不可逆动作重新审批 | 接受 |
| R14 | 供应商事件发生时断开太晚 | 数据已泄漏 | 短 TTL、异常检测、kill switch、审计；不能完全预防 | 接受为供应链风险 |
| R15 | 没有测量过跨 Work token 复用攻击 | 威胁模型假设可能过于乐观 | 红队场景 + 越权测试；T2/T3 门禁 | 需验证 |
| R16 | `mcp-auth.json` 迁移可能造成现有 MCP 登录失效 | 用户需重新登录 | 备份、保留 token、旧键只读别名、回滚 | 可接受 |
| R17 | GitHub 无时间戳/无自动重投，delivery 记录需长期保留 | 存储增长/旧重投重复 | 30 天 delivery + 业务键 + effect id；超期人工 | 接受 |
| R18 | webhook payload 注入 | 模型被诱导执行恶意指令 | 验签只证明来源；payload 标 untrusted；trust-boundary 处理 | 接受，依赖模块 18 |
| R19 | 观测性与脱敏冲突 | 审计不足或泄漏 | 只记录 hash/长度/typed code；安全事件单独审计；脱敏测试 | 需平衡 |
| R20 | 连接器生态/第三方 SDK 质量 | 能力声明不可信、行为漂移 | manifest pin + allowlist + 红队 + 运行时审计 | 接受 |

**最大的风险（单独点名）：** R1 + R2。provider 侧撤销与授权传播没有 SLA，Work 结束回收和时间盒扩权又缺少公开产品实证；这意味着“本地已经断开”不等于“外部世界已经不能再用”。本模块的应对不是假装能保证，而是把不确定性显式化：短 TTL、本地 epoch 立即拒绝、`revoke_pending` 可见、`Unconfirmed` 对账、UI 明示“provider 侧可能仍有效直到过期”。如果未来发现某类 provider 的撤销延迟不可接受，唯一正确的升级是改用 Work 级 token 或缩小 installation scope，而不是加长本地缓存。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 核查状态说明：“已核实”指调研阶段打开并核对该 locator；“修正”指原调研表述有误，本文按修正后的内容使用；“未核实”只出现在附录，不能作为决策依据。本地文件为本次会话抽查。所有网页引用只用于支撑其明确陈述的机制，不把厂商文档当成对 Kiana 行为的承诺。

### 本地用户材料与 Kiana 代码/设计

1. `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`，行 7、15–18、39、42、49–50、58、63。**已核实（本次通读）**。
2. `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md:382,483`（凭据拦截黑名单只拦 `auth.json`；`mcp-auth.json` 未拦；bypass 关闭拦截）。**已核实（本次抽查）**。
3. `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`，Work 身份/所有权/状态（`work_uid`、`work_id`、`run_id`、`conversation_id`、W1–W6、状态机）。**已核实（本次通读）**。
4. `crates/kiana-session/src/work_context.rs:26,110,232,283,294,370`（`ACTIVE_WORK_CUSTOM_TYPE`、`WorkContextCheckpoint`、`ScopedProjection`、`ScopeStatus`、`ContextScopeError`、`scope_projection`）。**已核实（本次抽查）**。
5. `crates/kiana-session/src/subagent/work_store.rs:765,980`（`WorkRecord`、`WorkHeader` 字段；未见 `facts`/`connector_grants`）。**已核实（本次抽查）**。
6. `crates/kiana-mcp/src/oauth/flow.rs:56,201,1581,1618-1697`、`provider.rs:163`（`McpOAuthState`、`CredentialKind`、`authorize_mcp`、共享 in-flight 刷新、`invalid_grant` 处理）。**已核实（本次抽查）**。
7. `crates/kiana-builtin-extensions/src/mcp/oauth.rs:9,48,434,769`（`mcp-auth.json` 键 `<mcpNamespace(name)>|<new URL(serverUrl)>`、`McpOAuthServerStore`、`with_lock`）。**已核实（本次抽查）**。
8. `crates/kiana-config/src/auth/storage.rs:11,38,948,1856`（`ReadOnlyAuthStorage`、`with_lock`、未知字段保留、MCP 存储复用）。**已核实（本次抽查）**。
9. `crates/kiana-ai/src/auth/resolve.rs:11,477-561`、`credential_store.rs:26,53,87`（`refresh_stored_oauth_credential`、`needs_refresh` 锁内二次检查、per-provider 串行门、取消语义）。**已核实（本次抽查）**。
10. `reference_project/open-swe/openswe/users/models.py:58`（`UserIdentity` 复合主键 `(provider, external_id)`，login/email 可变，稳定 person id）。**已核实（本次抽查）**。
11. `reference_project/open-swe/openswe/credential_scope.py:24-45`（线程可见性 public/private；系统线程不能用私有凭据；`private_owner_login` 匹配 actor）。**已核实（本次抽查）**。
12. `reference_project/open-swe/openswe/github/token.py:95-110`（`resolve_github_token`；用户未链接时抛 `GitHubUserAuthRequired`，不回退系统 token）。**已核实（本次抽查）**。
13. `reference_project/open-swe/openswe/webhooks/event_log.py:36-55,505-514`（`RETAINED_DAYS=14`、`_DELIVERY_WINDOW=24h`、`completion_key`、`event_claims.held/claim`）。**已核实（本次抽查）**。
14. `reference_project/open-swe/openswe/event_claims.py:1-120`（`(scope,key)` claim、失败 release、过期可重取、purge job）。**已核实（本次抽查）**。
15. `reference_project/open-swe/openswe/github/quota_gate.py:30-130`（`_MAX_HOLD=3600.0`、`/rate_limit` 豁免、per-installation hold、secondary limit）。**已核实（本次抽查）**。
16. `reference_project/open-swe/openswe/reconcile.py:37-119`（`reconcile_stale_runs(max_age_seconds=1800)`、cancel stale pending runs）。**已核实（本次抽查）**。
17. `reference_project/AutoGPT/autogpt_platform/backend/backend/api/external/v2/idempotency.py:39-205`（24h TTL、请求指纹、同键不同请求 422、in-flight 409、store 不可用 503）。**已核实（本次抽查）**。
18. `reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/integration_creds.py:266-272`、`backend/integrations/oauth/refresh_failure.py:86-99,250-280`（refresh 锁、definitive/transient、reconnect marker）。**已核实（本次抽查）**。
19. `reference_project/agentscope/src/agentscope/app/channel/_credential_binding.py:23-100`（`BindingState` 四态、600 秒、无状态跨副本、`provider_state`）。**已核实（本次抽查）**。
20. `reference_project/mastra/mastracode/sdk/src/providers/__tests__/oauth-rotation.test.ts:83-143`（OAuth fetch wrapper 跟随账号轮换）。**已核实（本次抽查）**。

### Provider / 平台文档

21. GitHub Docs, “Generating an installation access token for a GitHub App”（installation token 约 1 小时有效，按 installation 授权）。`https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app`。**已核实**。
22. GitHub Docs, “Validating webhook deliveries”（`X-Hub-Signature-256`，HMAC SHA-256，无时间戳头）。`https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries`。**已核实**。
23. GitHub Docs, “Handling failed webhook deliveries”（GitHub 不自动重投；支持 redeliver）。`https://docs.github.com/en/webhooks/using-webhooks/handling-failed-webhook-deliveries`。**已核实**。
24. GitHub Docs, “Rate limits for the REST API”（primary/secondary limits、`x-ratelimit-*`、`retry-after`）。`https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api`。**已核实**。
25. Stripe Docs, “Receive Stripe events in your webhook endpoint”（`Stripe-Signature` 的 `t`/`v1`、默认 300 秒容忍、失败重试最长约 3 天）。`https://docs.stripe.com/webhooks`。**已核实**。
26. Stripe Docs, “Idempotent requests”（幂等键至少保留 24 小时；同键不同参数报错；v2 对失败/部分成功会重试并返回更新后的响应）。`https://docs.stripe.com/api/idempotent_requests`。**修正（v2 行为）**。
27. Slack Docs, “Verifying requests from Slack”（`X-Slack-Signature`、`X-Slack-Request-Timestamp`、5 分钟窗口）。`https://api.slack.com/authentication/verifying-requests-from-slack`。**已核实**。
28. Slack Docs, “Events API”（3 秒内 ack、失败重试 3 次）。`https://api.slack.com/apis/events-api`。**已核实**。
29. Slack Docs, “Rate limits”（分层限流、429、`Retry-After`）。`https://api.slack.com/apis/rate-limits`。**已核实**。
30. Shopify Docs, “Webhooks”（订阅创建/更新/删除；连续失败后的自动删除/重试语义）。`https://shopify.dev/docs/apps/build/webhooks`。**已核实**。
31. Microsoft Graph Docs, “Change notifications lifecycle”（`reauthorizationRequired`、`missed`、`subscriptionRemoved`）。`https://learn.microsoft.com/en-us/graph/webhooks-lifecycle`。**已核实**。
32. Google Identity Docs, “OAuth 2.0”（refresh token 过期；测试状态 7 天；每 client refresh token 数量限制）。`https://developers.google.com/identity/protocols/oauth2#expiration`。**已核实**。
33. Google Identity Docs, “Incremental authorization”（逐步请求 scope）。`https://developers.google.com/identity/protocols/oauth2/web-server#incrementalAuth`。**已核实**。
34. Atlassian Docs, “OAuth 2.0 (3LO)”（refresh token 轮换、长期不活跃过期）。`https://developer.atlassian.com/cloud/oauth/2.0/oauth2-3lo/`。**已核实**。
35. Auth0 Docs, “Refresh Token Rotation”（rotation + reuse detection，旧 token 复用作废 token family）。`https://auth0.com/docs/secure/tokens/refresh-tokens/refresh-token-rotation`。**已核实**。

### 标准与研究

36. RFC 9700, “Best Current Practice for OAuth 2.0 Security”, 2025。locator：§“Refresh Token Protection”、§“Audience Restriction”。**修正（audience 限制：AS 侧 SHOULD，RS 侧 MUST；原文没有把两者都写成 MUST）**。`https://www.rfc-editor.org/rfc/rfc9700`。
37. RFC 9449, “OAuth 2.0 Demonstrating Proof of Possession (DPoP)”, 2023。locator：§4（DPoP Proof JWT）、§5（Protected Resource Access）。**已核实**。`https://www.rfc-editor.org/rfc/rfc9449`。
38. RFC 8693, “OAuth 2.0 Token Exchange”, 2020。locator：§1、§4.1（Token Exchange Request）。**已核实**。`https://www.rfc-editor.org/rfc/rfc8693`。
39. RFC 7009, “OAuth 2.0 Token Revocation”, 2013。locator：§2.1（Revocation Request）、§2.2（Revocation Response）。**已核实**。`https://www.rfc-editor.org/rfc/rfc7009`。
40. RFC 8252, “OAuth 2.0 for Native Apps”, 2017。locator：§7.2（External User-Agent）、§7.3（Embedded User-Agent）、§8.1（Loopback Interface Redirection）。**修正（原文要求外部用户代理并排除可嵌入 WebView；应用内浏览器标签属于可接受的外部用户代理，不是“必须系统浏览器”的绝对要求）**。`https://www.rfc-editor.org/rfc/rfc8252`。
41. RFC 2104, “HMAC: Keyed-Hashing for Message Authentication”, 1997。locator：§2（HMAC Definition）。**已核实**。`https://www.rfc-editor.org/rfc/rfc2104`。
42. D. Fett, R. Küsters, G. Schmitz, “A Comprehensive Formal Security Analysis of OAuth 2.0”, CCS 2016。locator：§“Authorization Code Interception”/OAuth 安全模型。**已核实**。
43. A. Pang et al., “Zanzibar: Google's Consistent, Global Authorization System”, USENIX ATC 2019。locator：§2（Data Model）、§3.1（External Consistency / bounded-staleness snapshot reads）。**修正（原文没有“fully consistent read”；读一致性是 external consistency，快照读有界 staleness）**。`https://www.usenix.org/conference/atc19/presentation/pang`。
44. A. Birgisson et al., “Macaroons: Cookies with Contextual Caveats for Decentralized Authorization in the Cloud”, NDSS 2014。locator：§3（Caveats）与 pp.1593–1597（性能评估）。**已核实（locator 已修正）**。
45. H. Garcia-Molina, K. Salem, “Sagas”, SIGMOD 1987。locator：§3（Compensation）、§4（Long-lived transactions）。**已核实**。
46. P. Helland, “Life beyond Distributed Transactions: an Apostate's Opinion”, CIDR 2007。locator：全文（跨边界幂等/对账论证）。**已核实**。
47. T. Akidau et al., “MillWheel: Fault-Tolerant Stream Processing at Internet Scale”, PVLDB 6(11), 2013。locator：§3.2（Watermarks）。**已核实**。
48. T. Akidau et al., “The Dataflow Model”, PVLDB 8(12), 2015。locator：事件时间/处理时间/窗口。**修正（原论文没有使用“allowed lateness”这一术语；该术语主要出现在 Beam/Flink 的实现文档中）**。
49. N. Bronson et al., “Metastable Failures in Distributed Systems”, HotOS 2021。locator：§2–§3（metastable failure 与重试放大）。**已核实**。
50. Google SRE Book, “Handling Overload”。locator：retry budget 段。**修正（“最多 3 次尝试”包含第一次，即最多 2 次重试）**。`https://sre.google/sre-book/handling-overload/`。
51. AWS Architecture Blog, “Exponential Backoff and Jitter”, 2015-03-04。locator：全文。**已核实**。`https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/`。
52. Temporal Docs, “Activities — Activity idempotency”。locator：Activity idempotency 段。**已核实**。`https://docs.temporal.io/activities#activity-idempotency`。
53. DBOS Docs, “Durable workflows / exactly-once”。locator：workflow/step 恢复语义。**已核实**。`https://docs.dbos.dev/`。
54. J. Samuel et al., “Survivable Key Compromise in Software Update Systems”（TUF）, USENIX ATC 2014。locator：作者行与 §3（roles/keys）。**修正（作者是 Dingledine 等，不是 Diaz；原调研作者名有误）**。`https://www.usenix.org/conference/atc14/technical-sessions/presentation/samuel`。
55. S. Torres-Arias et al., “in-toto: Providing farm-to-table guarantees for bits and bytes”, USENIX Security 2019。locator：§1（部署规模表述）。**修正（原文是“millions of people daily”，不是 DAU）**。`https://www.usenix.org/conference/usenixsecurity19/presentation/torres-arias`。
56. OWASP, “LLM06:2025 Excessive Agency”。locator：风险描述与缓解。**已核实**。`https://genai.owasp.org/llmrisk/llm06-excessive-agency/`。
57. Google Cloud Threat Intelligence, “The Weight of a Compromised Supply Chain: The Salesloft Drift Breach”, 2025。locator：OAuth token 横向访问与影响范围。**已核实**。
58. CircleCI, “Incident Report for January 4, 2023 Security Incident”, 2023。locator：初始入侵（12 月 16 日，SSO 会话 cookie）与后续外泄阶段。**修正（原调研把 SSO cookie 窃取说成 12 月 22 日外泄阶段的一部分；实际是 12 月 16 日初始入侵）**。`https://circleci.com/blog/jan-4-2023-incident-report/`。
59. Microsoft, “Preventing and detecting illicit consent grants”。locator：同意钓鱼与检测/缓解。**已核实**。`https://learn.microsoft.com/en-us/azure/active-directory/manage-apps/protect-against-consent-phishing`。

### Kiana 架构与模块设计（内部约束）

60. `ARCHITECTURE.md` §4.3（所有落盘/模型/协议 JSON 走 `kiana-json`）。**已核实（项目指令）**。
61. `/tmp/kplan/work-design/modules/20-recovery-failure.md`，D2（效果四分类、dispatch/result 两阶段、`outcome_unknown`、幂等键）。**已核实（本地设计文档）**。
62. `/tmp/kplan/work-design/modules/10-work-scheduler.md`，事件路径（`webhook/connector → IngressAppend → Dedupe → ...`）、去重窗口、风暴断路器。**已核实（本地设计文档）**。
63. `/tmp/kplan/work-design/modules/04-human-attention.md`，D2/D3（ACT/ASK/DEFER、阻塞由阶段与可逆性决定）、审批与注意力原则。**已核实（本地设计文档）**。
64. `/tmp/kplan/work-design/modules/15-receipt-evidence.md`，D7（`Fact` 三态、版本、依赖失效、只投影 Current）。**已核实（本地设计文档）**。
65. `/tmp/kplan/work-design/modules/18-trust-boundary.md`，能力信封、egress gate、secret handle、manifest version 与红队。**已核实（本地设计文档）**。
66. `/tmp/kplan/work-design/modules/09-agent-profile-sdk.md`，`CapabilityDescriptor`、manifest/version hash、未知能力 fail-closed。**已核实（本地设计文档）**。
67. `/tmp/kplan/work-design/modules/02-work-ledger.md`，Work 账本/所有权/扩展点。**已核实（本地设计文档）**。
68. `/tmp/kplan/work-design/modules/22-eval-and-gates.md`，同一 DeepSeek 三 arm、独立验收率/误判完成率/成本指标、预注册判胜规则。**已核实（本地设计文档）**。

### 附录：未核实项（只用于说明证据缺口，不作为决策依据）

- **U1** Nango、Composio、Arcade 等连接器平台本次未打开/未调研（检索配额），不对其机制作任何陈述。**未核实**。
- **U2** “Work 结束时 provider 侧撤销 token”的公开产品实现与效果，未找到可引用证据。**未核实**。
- **U3** “时间盒扩权”在公开产品中的直接实证与失败案例，未找到可引用证据。**未核实**。
- **U4** 连接器 manifest 与红队/能力账本联动的行业标准，未找到可引用证据。**未核实**。
- **U5** 不可逆外部效应的标准补偿协议（跨 provider），未找到可引用证据。**未核实**。
- **U6** provider 撤销/授权传播延迟的 SLA 或实测数据，未找到可引用证据。**未核实**。
- **U7** 跨 Work token 复用攻击的测量研究，未找到可引用证据。**未核实**。
