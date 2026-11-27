# Work 交互面契约抽取：模块 26–29

> 用途：作为模块 30（Work 交互面：TUI）与模块 31（Work 交互面：Desktop）的输入契约，不是对 26–29 的重新设计。
>
> 引用格式：`26 D8 L356` 表示 `/tmp/kplan/work-design/modules/26-model-capability-fit.md` 的 D8 节第 356 行；`MC-3 L35` 表示该文件「关键不变量」第 35 行。行号以 2026-11-27 本地文件为准。原文摘录用「」，省略用 `…`。凡模块没有定义的 UI 组件、命令、路由或协议，本文明确标为「未定义」，不把建议写成既有设计。
>
> 工程硬约束（30/31 同样适用）：主程序运行在单线程 `tokio::task::LocalSet`；取消用 `CancellationToken` 沿调用链显式传递，不用轮询/超时替代；落盘、协议、模型 JSON 一律走 `kiana-json`；不升级依赖，新增依赖需同步 `ARCHITECTURE.md` 附录 A；`tauri` 依赖不进根 workspace；桌面壳经 `kiana-host` sidecar（stdio JSONL）与后端通信。

## 0. 总览

| 模块 | 交互面成熟度 | 已定义的可见对象 | 已写出的 TUI/桌面落点 | 主要 UI 风险 |
|---|---|---|---|---|
| 26 模型能力适配 | 低：只有可见性要求，无界面 | 选型摘要、完整决策、替换/降级/耗尽标签 | 无代码落点；只有 D8/D9 两条约束 | 标签语义、事件到通知的缺口、`UNVERIFIED` 无展示规范 |
| 27 通知投递 | 中高：outbox/ack/深链/渠道能力完整 | 通知记录、投递尝试、ack 水位、链接解析、审计 | D11 适配器落点 + 阶段 3 的 TUI/RPC 条目 | 通知中心/inbox 未设计；TUI 同时是渠道和应用内面 |
| 28 Work portfolio | 中：对象与命令完整，读模型强 | 快照、关系、claim、依赖、约束集、pin/deadline | P1/P2 的 `/work`、`/portfolio` 命令与片段 | 无客户端快照/事件协议；pin 与焦点易混；与 29 的 blocked 冲突 |
| 29 连接器生命周期 | 低：大量 UI 义务，无界面设计 | 安装、凭据状态、授权、效应、订阅、健康 | 无组件/命令/路由；仅零散义务 | NeedsReauth/Unconfirmed/断开影响范围没有承载面 |

---

## 1. 模块 26：模型能力适配（model-capability-fit）

### 1.1 用户可见对象

模块 26 的目标不是做一个「模型选择界面」，而是让选型可审计、可解释。以下对象可成为交互面对象，但模块没有定义任何 UI 组件。

| 对象 | 关键字段 / 状态 | 可见性 | 生命周期 |
|---|---|---|---|
| `ModelFingerprint` | `provider_id`、`model_id`、`version`、`api`、`request_shape_hash`（26 D2 L149） | 用户/调试详情；PM 只看摘要 | 每次派发确定；fingerprint 变化触发 `CapabilityDrift`（D2 L152） |
| `PinQuality` | `Unpinned` 等；未固定版本的模型结论最高 `Provisional`，真实模型报告必须标 `UNVERIFIED`（D2 L150） | 用户可见标签；不得隐藏 | 随 fingerprint 冻结到 Run 结束（MC-6 L38） |
| `ModelCapabilityProfile` / `CapabilityClaim` | `dimension × task_class × adaptation_hash → Supported(level) / Degraded(conditions, level) / Unsupported / Unknown`，每条带 evidence id、有效期（D1 L117） | 不作为主界面；详情/调试可查；PM 不注入完整画像（D8 L357） | 不可变、内容寻址；`profile_hash` 版本化；过期/漂移转 `Stale`（D6 L288） |
| `FitDecision` | `chosen`、`adaptation`、`fallback_chain`、`rejected`、`substitutions`、`degraded`、`reason_codes`、`catalog_digest`、`algorithm_version`、`decision_hash`（类型 L566–577） | 用户/调试入口可查看完整决策与 evidence id；不展示 secret 与凭据（D8 L358） | 每次派发写 Run 账本或会话条目，带哈希，可复算（D8 L355、L359） |
| `ModelFitSubstitution` | `requested`、`chosen`、`reason_codes`（D3 L184） | 用户可审计；PM 只看摘要 | 随替换事件写入；不得静默 |
| `AdaptationPlan` / `adaptation_hash` | 分解策略、有效上下文、上下文形状、工具协议、最大暴露工具数、回执策略、thinking level、理由（D4 L215–219） | 详情；UI 至少显示「已适配/已降级」 | 随 Run 冻结；可关闭做消融（D4 L219） |
| `ModelFitExhausted` | 带部分回执与未知项（D5 L251） | 必须显式呈现，不能显示成「完成」 | 终局；每 Work 的 last-resort 至多一次（MC-4 L36） |
| `ModelFitUnaffordable` / `ConstraintConflict` | 预算不足以满足能力；能力与预算冲突时保守优先并记录事件（D10 L417–418、L431） | 用户/PM 需看到 typed 原因 | 每次决策 |
| `WeakModelDiversity` | 只有一个 provider 时的 reviewer 独立性标记（D3 L186） | 必须显示；不得宣称独立模型评审 | 随评审 Run |
| `unprofiled` | 无画像模型显式放行后的标记（D1 L120） | 报告与事件必须标 | 随该模型使用 |

UI 不应发明的对象：单一「模型分数」、星级、跨任务类别排名（D1 L117 明确禁止）。

### 1.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 是否需确认 |
|---|---|---|---|---|
| 查看选型摘要 | 看当前 Run/节点是否替换、降级、耗尽（D8 L357） | 有 Work/Run 查看权限 | 只读 | 否 |
| 查看完整决策 | 看候选、被拒原因、替换、适配、`decision_hash`、evidence id（D8 L355、L358） | 用户/调试入口；权限校验 | 只读；不得展示 secret/凭据（L358） | 否 |
| 查看能力证据 | 按 `evidence_id` 回溯受控评测/现场轨迹 | 同上 | 只读；`FieldTrace` 只能证明降级，不能证明升级（D6 L288） | 否 |
| 显式允许无画像模型 | 配置 `allow_unprofiled=true`；事件与报告标 `unprofiled`（D1 L120） | 显式配置，不是默认 | 影响后续 fit；不改变在途 Run | 是，配置级显式动作 |
| 重置模型健康/隔离 | `Terminal` 失败后「隔离到目录刷新或用户重置」（D5 L254） | 用户显式操作 | 只影响未来 fit；不改变当前 Run | 建议二次确认（模块未规定） |
| 关闭适配做消融 | `adaptation off`（D4 L219） | 评测/调试配置 | 不得用于生产静默降级 | 配置级 |
| 切换模型/否决替换 | **未定义**：替换只发事件，不是审批；PM 不选模型（接口表 L666） | — | 仅步骤边界可换（MC-5 L37） | 不适用 |

没有「批准模型替换」操作。D3 L184 要求的是「显式 + 事件 + 可审计」，不是用户确认。若 30/31 希望提供 veto，只能设计成配置或预先绑定，不能把替换改成审批而不改 26 的契约。

### 1.3 前台必须遵守的硬规则

- **26 D1 L117**：不以单一分数、星级或排名表示模型；画像由条件化 claim 组成。UI 不得把 `CapabilityProfile` 压成一个总分或排行榜。
- **26 D1 L119**：必需能力为 `Unknown` 时 fail-closed；可选能力 `Unknown` 时选保守适配。UI 不得把 `Unknown` 画成「支持」或绿色。
- **26 D1 L120**：无画像模型 = 全 `Unknown` + `Conservative`；`allow_unprofiled=true` 放行时，报告与事件必须标 `unprofiled`。
- **26 D2 L150**：`Unpinned` 不阻止派发，但结论最高 `Provisional`；真实模型报告必须标 `UNVERIFIED`，不得声称「同模型」。
- **26 D2 L152**：fingerprint 变化 → `CapabilityDrift`；在途 Run 保持 pin 到结束，新 Run 重新 fit；旧 Run 标 `Interrupted/Superseded`，不得标 failed。
- **26 D3 L184**：任何替换必须显式，写 `ModelFitSubstitution` 并发事件；PM 只看摘要，用户可审计。
- **26 D3 L186**：只有一个 provider 时标 `WeakModelDiversity`，必须叠加确定性测试与证据核验，不得宣称独立模型评审。
- **26 D5 L251**：降级动作顺序固定；`ModelFitExhausted` 必须带部分回执与未知项。UI 不得把耗尽显示成成功，也不得隐藏未知项。
- **26 D5 L252**：只在步骤边界切换模型；UI 不得提供「运行中热切换」。
- **26 D6 L288**：`Stale` 画像不得满足 `Required = Supported` 的硬选择；`FieldTrace` 只能降级或待复核，不能升级。UI 不得用现场成功给模型「升级」。
- **26 D8 L357**：PM 只看 `SituationPacket.model_fit` 摘要（建议 ≤200 tokens），不得注入完整画像。
- **26 D8 L358**：用户/调试入口可看完整决策与 evidence id；不展示 secret 与凭据。
- **26 D8 L359**：`FIT_ALGORITHM_VERSION` 进入 `decision_hash`，UI 展示的决策必须可复算。
- **26 D10 L416–418**：能力过滤先于预算；冲突时保守优先（更高能力/更独立）并记录 `ConstraintConflict`；UI 不得把「省钱降档」说成能力适配。
- **26 MC-3 L35**：任何适配不得降低验收标准、证据最低要求、权限包络；UI 不得把被适配的 Run 显示成「验收更容易」。
- **26 MC-4 L36**：每 Work 至多一次 last-resort；UI 不得暗示可以无限换模型直到成功。
- **26 MC-6 L38**：模型指纹与适配哈希随 Run 冻结，运行中不热切换。
- **26 D9 L404**：P0 先引擎与测试，UI 最后。30/31 不应把 26 的 UI 当作 P0 依赖；但事件/字段契约必须提前冻结，避免 UI 二次改协议。

### 1.4 模块已写的 TUI/desktop/interactive 落地条目

模块 26 **没有任何 TUI、desktop 或 interactive 的代码落点**，也没有命令、面板或路由。全文与 UI 相关的只有可见性约束和顺序约束：

> 「事件：`ModelFitSelected`、`ModelFitSubstitution`、`AdaptationApplied`、`ModelFitDegraded`、`ModelFitExhausted`；旧消费者忽略未知类型（与 02 事件协议版本门控一致 [2]）。」（26 D8 L356）

> 「PM 只看 `SituationPacket.model_fit` 摘要（建议 ≤200 tokens）：是否替换、是否降级、是否耗尽、影响哪些节点；**不注入完整画像**（05 PI-3 [20]）。」（26 D8 L357）

> 「用户/调试入口可查看完整决策与 evidence id；不展示 secret 与凭据。」（26 D8 L358）

> 「- **先做 UI 的诱惑**：P0 先引擎与测试，UI 最后。」（26 D9 L404）

接口表也只说 PM 不选模型、不读完整画像：「PM 不选模型、不读完整画像（PI-3）」（26 接口表 L666）。D9 L382–397 列出的落地是 `kiana-work-protocol` 类型、新纯 crate `kiana-model-fit`、`kiana-config/src/models/fit.rs`、`kiana-session`、`kiana-evals`，没有 UI crate。

结论：30/31 需要自行设计「选型详情/审计视图」，26 只保证数据与事件存在，不保证有现成入口。

### 1.5 需要推送给客户端的事件/快照字段

模块只定义了事件名（D8 L356），没有定义 payload schema、版本号、排序或快照格式。以下是 30/31 必须补齐的最小字段建议；字段本身来自 26 的类型定义，但**载荷契约属于未定义**。

- 事件：`ModelFitSelected`、`ModelFitSubstitution`、`AdaptationApplied`、`ModelFitDegraded`、`ModelFitExhausted`（D8 L356）；另有 `ConstraintConflict`（D10 L418）。
- 每个事件至少需要：`work_uid`、`run_id`、节点/步骤 id、`fingerprint`、`profile_hash`、`adaptation_hash`、`decision_hash`、`catalog_digest`、`algorithm_version`。
- 替换类：`requested`、`chosen`、`reason_codes`、是否 `degraded`、`fallback_chain` 摘要。
- 耗尽类：`ModelFitExhausted` 的部分回执、未知项、已尝试的 fallback、最后一次失败分类。
- 标签类：`pin_quality`（`Unpinned`）、`UNVERIFIED`、`Provisional`、`Stale`、`WeakModelDiversity`、`unprofiled`。
- 详情快照：完整 `FitDecision`、`AdaptationPlan`、被拒候选与原因、evidence id、健康状态与 cooldown。
- 投影分层：PM 只收 `SituationPacket.model_fit` 摘要；用户/调试入口才收完整决策；任何投影都不得含 secret/凭据（D8 L357–358）。
- 客户端必须能渲染五种状态：已选、已替换、已降级、已耗尽、约束冲突；不能用「完成/失败」二元覆盖。

### 1.6 与其他模块的 UI 矛盾或空白

- **26 与 27**：26 定义了 `ModelFitDegraded`/`ModelFitExhausted` 事件，但 27 的 `IntentKind` 只有 `Progress/Final/DecisionRequired/Reminder/Digest/Failure`（27 类型 L728），没有「模型能力」类；谁把模型耗尽转成通知、用哪个 kind、什么级别、是否需要决定，未定义。
- **26 与 27**：`UNVERIFIED`、`Provisional`、`unprofiled`、`WeakModelDiversity` 是必须可见的标签，但 27 的 `RecipientProjection` 字段白名单（27 D8 L474）没有这些字段，外部通知无法携带；应用内面也必须自行补。
- **26 与 28**：26 的 `ModelFitExhausted` 可能让 Work 停滞，28 的 `blocked` 是 `(snapshot, candidate)` 纯函数、不入库（28 D6 L222）；两者不是同一概念，UI 不得把「模型耗尽」画成 portfolio 的 `blocked`。
- **26 自身**：D8 L358 说「用户/调试入口」，但没有定义入口形态（命令、面板、CLI、RPC）；30/31 需要决定 TUI 用 `/model-fit` 还是 Run 详情页，桌面用哪个面板。
- **26 与工程约束**：决策详情包含候选列表、被拒原因、evidence id，可能很长；26 没有分页/长度上限，30/31 必须定义截断与「查看完整」路径，且不能泄漏 secret。
- **26 的「UI 最后」与 27/28 的早期 UI 落点冲突**：27 阶段 3 已要求 TUI adapter（27 L1141–1143），28 P1 已要求 `/work`、`/portfolio` 命令（28 L825、L834）；30 若严格按 26 的「UI 最后」，会与 27/28 的验收顺序冲突。建议 30 用「协议先行、界面后置」解释，而不是推迟全部 UI。

---

## 2. 模块 27：通知投递（notification-delivery）

### 2.1 用户可见对象

| 对象 | 关键字段 / 状态 | 生命周期 |
|---|---|---|
| `AttentionRequest`（L1） | `subject`、`level`、`urgency`、`deadline`、`quiet_hours`、`delivery_plan`、`subject_label`、`decision_needed`（接口表 L1063 行） | 由 human-attention 产生；notify 只消费，不重新分级（D6 L388） |
| `NotificationRecord`（L2 outbox 行） | `notification_id`、`kind`、`state`、`fact_version`、`fact_seq`、`attempts`、`next_attempt`、`parked_until`、`superseded_by`、`projection`、`audit_seq`（类型 L769–794） | 状态：`Pending`、`Inflight`、`Accepted`、`Failed`、`Superseded`、`Expired`；`Seen`/`Dismissed` 不是行状态（D3 L274） |
| `DeliveryAttempt` | 渠道、端点、时间、错误分类、provider message id、请求/响应摘要（D3 L275；类型 L797–805） | 每次尝试一条；adapter 只尝试一次（D4 L315–316） |
| `Endpoint` / `ChannelCapability` | `endpoint_id`、渠道、地址引用、能力、设备标签、最后在线、撤销（类型 L840–859） | 可注册/禁用/撤销；撤销后不再投递（接口表 L1078） |
| 渠道能力 | TUI/OSC→`Accepted`；系统/桌面 toast→`Accepted`；邮件→`Accepted`；Push→`Sent`；IM→`Sent`；应用内通知面板→`Seen`；`Delivered` v1 不使用（D3 L276–287） | 每渠道固定；UI 必须按上限显示 |
| `RecipientProjection` / `OutboundMessage` | `level`（Internal/Public）、`title`、`one_line`、`decision_needed`、`risk`、`deadline_ms`、`link`、`evidence_ref`（仅 Internal）、`renderer_version`、`redaction_version`、`body_digest`（类型 L868–880）；发送消息含 `notification_id`、`title`、`body`、`link`、`actions`（L998–1005） | 入箱时生成；出网前二次脱敏（D8 L471–475） |
| `AckFact` / `AckWatermark` | `principal`、`notification_id`、`device_id`、`kind`（`Seen`/`Dismissed`/`Acted`）、`at_seq`、`at_ms`（D9 L506）；per-principal 水位取 `max(at_seq)`（L507 附近） | 单条 first-wins；`Dismissed` 不阻止后续 `Seen`（D9 L508） |
| 未读数 | 只由 `Seen` 决定；`Dismissed` 只影响展示、不减未读（D9 L527） | 水位变化后重算 |
| `DeepLink` / `LinkResolution` | 应用内 `kiana://w/{work_uid}/r/{run_id}?n=&a=&v=&as_of=`（D7 L428–430）；外部 HTTPS 只读 `cap`（D7 L439）；解析结果 `Valid/Superseded/Expired/Forbidden/NotFound`，另加墓碑（D7 L432–438） | 打开时按当前权威解析；旧链接显示「已被取代/已过期」 |
| `AuditRecord` | 哈希链字段、`request_digest`、`response_code`、`error_class`、`projection_digest`、`prev_hash`、`entry_hash`（D10 L543） | 追加式；每条通知一条链；可 verify |
| `DeliveryPlan` / `EscalationRung` | `levels ≤ 3`、`quiet_hours`、`override_quiet`、`channels`（类型 L751–756）；默认阶梯表（D6 L389–396） | 由 human-attention 给；notify 不重新分级 |
| `IntentKind` | `Progress`、`Final`、`DecisionRequired`、`Reminder`、`Digest`、`Failure`（类型 L728） | 决定是否可合并；终局/审批永不合并（D5 L355–356） |

### 2.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 是否需确认 |
|---|---|---|---|---|
| ack 为 `Seen` | 用户看到了通知/目标；是 `Seen` 的唯一来源（D1 L216） | 用户在 Kiana 内显式打开/标记/处理 | 单条 first-wins（D9 L508）；晚到 `Seen` 只更新端点、停止提醒 | 否（本身是显式动作） |
| ack 为 `Dismissed` | 主动忽略，不等于看到（D9 L506）；只影响该端点展示，不减未读（D9 L516、L527） | 同上 | `Dismissed` 不阻止后续 `Seen`（L508） | 否 |
| ack 为 `Acted` | 用户在应用内完成动作（打开审批并批准/拒绝、处理询问）；审批决定仍由 approval broker 记录（D9 L506） | 有审批/询问资格 | 不能替代审批决定；first-wins | 否 |
| 清除全部 | 批量写 `Dismissed` 事实（D9 L516） | 用户显式操作 | 不全局删除 outbox；不影响未读计数以外的审计 | 建议确认（模块未规定） |
| 打开深链 | 解析当前权威；显示 `Valid/Superseded/Expired/Forbidden/NotFound`；可预选 Work，但不自动切焦点（D7 L432–441） | 登录/鉴权；外部 `cap` 绑定 viewer 且 ≤10 分钟（L439） | 打开后若版本已变，顶部显示「通知发出后已有更新」（L442） | 否；切换焦点需用户确认「切换」 |
| 审批（同意/拒绝） | 只在应用内审批面板；外部链接只能跳到应用内，不能直接批准（D7 L440） | approval broker 鉴权、参数绑定、一次性 nonce、TTL | 审批决定 first-wins（由 broker）；通知侧 `Acted` 只是事实 | 是，显式点击 |
| 注册/禁用/撤销端点 | 端点表操作（D9 L506–516 区间；接口表 L1078） | per-principal/device 权限 | 撤销后不再投递；不影响已有 outbox 行 | 建议确认（模块未规定） |
| 诊断查询 | `kiana notify status/failed/audit/explain`；RPC `notify.status/list/audit/verify/ack`（D10 L547–548） | 运维/用户权限 | 只读；`ack` 是写操作 | 否 |
| 手动重发 | **未定义**：模块只说 dispatcher 重试、失败 park，没有 UI 手动重发命令 | — | — | — |

通知操作不改变 Work/Run/审批状态：Work、Run、审批等待不因通知未送达而阻塞、降级或暂停（D1 L217）；通知失败只写投递事实和诊断，不写 Work 状态（D1 L218）。UI 不得用「已送达/未读」推断工作是否完成。

### 2.3 前台必须遵守的硬规则

- **27 D1 L216**：`Accepted`、`Sent`、`Delivered`、`Seen` 不同级；`Seen` 只由用户在 Kiana 内的显式动作产生，渠道 read/open 回执只作提示，不升级为 `Seen`。
- **27 D1 L219**：UI 必须带限定词——TUI 显示「已发出（终端不保证显示）」，邮件显示「已交给邮件服务」，push/IM 显示「已发送」，只有用户 ack 显示「已读/已处理」。
- **27 D1 L217–218**：Work/Run/审批不因通知未送达而阻塞；通知失败不改 Work 状态。UI 不能用通知状态冒充 Work 状态。
- **27 D3 L274**：outbox 行状态只有 `Pending/Inflight/Accepted/Failed/Superseded/Expired`；`Seen/Dismissed` 不是行状态，必须显示在 ack 水位，而不是投递状态机里。
- **27 D3 L280–285**：按渠道能力表显示最大可证等级；应用内通知面板才可能到 `Seen`。
- **27 D3 L287**：`Delivered` v1 不使用；UI 不得显示「已送达」。
- **27 D3 L288**：`Seen` 只由 ack 水位派生，不是渠道布尔值；邮件 open、IM 蓝勾只作 `ReceiptHint`。
- **27 D3 L289**：失败不是行状态；可重试失败留在 `Pending` + `next_attempt_at`，渠道不可用进 park。
- **27 D4 L315–316**：只有一个重试层（dispatcher），adapter 不重试。UI 不得提供「adapter 重试」或重复发送按钮。
- **27 D4 L323**：`claim_token` 64 hex、`claim_expires_at=now+60s`；同一 `(notification_id, endpoint_id)` 最多一个 `Inflight`。UI 显示「发送中」必须来自 claim，不得本地猜。
- **27 D4 L325**：不承诺外部零重复；UI 不得承诺「只发一次」。
- **27 D5 L355–356**：`Final`、`DecisionRequired`、`Reminder`、`Digest`、`Failure` 永不合并；终局与审批各自独立成行。
- **27 D5 L357**：进度合并窗口固定（30s 活跃/5min 空闲/最多 20 条）；UI 不得把被合并的进度显示成丢失。
- **27 D5 L358**：新版本显式 `Superseded`，`superseded_by` 指向新行；不静默丢弃。
- **27 D6 L388**：notify 不判断重要性，阶梯来自 `DeliveryPlan`；UI 不得自行重分级。
- **27 D6 L400**：ack、审批决定、问题关闭、supersede/expiry 取消所有未执行级别；已发出的外部消息不撤回，只停止后续提醒。
- **27 D7 L431**：链接只带定位，不带决定；禁止 `decision=approve`、`approve_token`、`args_digest` 作为可执行凭证。
- **27 D7 L432–437**：打开时解析 `Valid/Superseded/Expired/Forbidden/NotFound`；`Forbidden` 不泄露标题、内容、是否存在。
- **27 D7 L439**：外部 `cap` 是只读能力，绑定 `(notification_id, viewer_principal, scope=view, exp≤10min)`；不是审批能力。
- **27 D7 L440**：审批动作只在应用内；GET 无副作用；一次性 nonce；PKCE/App Links。
- **27 D7 L441**：不静默切换焦点；打开链接可预选 Work，用户确认「切换」后才调用 `work_context` 显式 focus；后台通知永不改焦点。
- **27 D7 L442**：当前版与通知版不同时，顶部显示「通知发出后已有更新」，不把旧结论当当前结论。
- **27 D8 L471–472**：入箱时按收件人和级别投影；Internal/Public 分离。
- **27 D8 L474**：字段白名单，不是黑名单；新增字段默认 Internal，显式标 Public 才能出网。
- **27 D8 L475**：出网二次脱敏；命中 `RedactionHit`，不记录原值。
- **27 D8 L476**：长度上限：TUI 标题 80 字节/正文 240 字节；系统 64/256；邮件/IM 200/2KB；超长截断并附「查看详情」。
- **27 D8 L479**：通知事实不含敏感内容；证据/工具输出/diff 不进 notify 持久化层，详情通过深链回源。
- **27 D9 L508**：单条通知 ack first-wins；后续设备 `Seen` 只更新自己的端点状态，不再触发提醒。
- **27 D9 L513**：本机 TUI 无推送时，在下次输入/焦点回归/下一回合拉取 ack/supersede；UI 不得假设实时推送。
- **27 D9 L527**：未读数只由 `Seen` 决定；`Dismissed` 不减未读，只隐藏；UI 必须区分「忽略」与「已读」。
- **27 D10 L543–549**：审计是哈希链、只存摘要；`Accepted/Sent` 不证明工作完成；诊断接口与事件必须可回答「为什么没发/为什么合并/为什么 park」。
- **27 D12 L634**：`enabled=false` 不创建 outbox 行、不投递；应用内审批弹窗、inbox 未读仍由 UI/attention 负责，不受开关影响。
- **27 D13 L668**：启动只发一条摘要（每 principal 最多一条），列未读终局、待审批、失败项数量与入口；终局仍留在 inbox/Work 时间线（L669）。
- **27 接口表 L1073**：TUI/desktop 实现 `ChannelAdapter`、`ack(notification_id, kind)`、`capability()`；adapter 不重试；ack 只在用户显式动作；终端不支持 → `ChannelUnavailable`/`Accepted` 无显示证据。

### 2.4 模块已写的 TUI/desktop/interactive 落地条目

模块 27 是四个模块中唯一明确写出 TUI/桌面适配器落点的：

> 「TUI：`kiana-interactive/src/interactive_mode/events.rs` 与 `kiana-tui/src/terminal.rs`，实现 `TuiAdapter`（OSC 9/能力探测/长度上限/清洗）；把 `Terminal::notify` 作为发送原语，不再直接由回合结束逻辑调用。」（27 D11 L592）

> 「RPC/桌面：`kiana-rpc-print/src/event_feed.rs` 增加 `notify.*` 事件与 ack 方法；未来桌面壳通过 sidecar 订阅。」（27 D11 L593）

> 「系统通知：v1 先复用 TUI/OSC；桌面原生通知在 desktop 壳接入时实现 adapter，不在本 crate 引入 GUI 依赖。」（27 D11 L594）

阶段 3 进一步给出可执行条目：

> 「- TUI adapter：`kiana-interactive` 的 `notify_turn_end`/`notify_background_task_completed` 改为调用 dispatcher；`kiana-tui` 保留 `Terminal::notify` 作为发送原语，增加能力探测和长度上限。」（27 L1141）

> 「- RPC/event feed：`notify.*` 事件、`notify.ack`、`notify.status`；桌面壳后续接入。」（27 L1142）

> 「- 深链：TUI 内 `/open` 或点击；解析后预选 Work，不自动切焦点；审批动作仍走现有审批面板。」（27 L1143）

现状与接口也标明了底座：

> 「| `crates/kiana-interactive/src/interactive_mode/events.rs:127-128` | `should_notify_turn_end` 每个非重试/非中止回合结束都触发 | 缺少注意力分级、合并、安静时段、ack |」（27 现状表 L1096 行，原文为表格行）

> 「| `crates/kiana-tui/src/terminal.rs:345-357` | `format_terminal_notification` 拼 OSC 9，清洗控制字符 | 无长度上限；无能力探测；不能证明显示 |」（27 现状表 L1098 行）

> 「| `crates/kiana-tui/src/terminal.rs:1696-1699` | `Terminal::notify` 写 raw 序列 | fire-and-forget，没有回执/重试/审计 |」（27 现状表 L1099 行）

接口表：「TUI / desktop → notify：`ChannelAdapter` 实现；`ack(notification_id, kind)`；`capability()`；adapter 不重试；ack 只在用户显式动作……」（27 接口表 L1073 行）。

**没有写出的**：应用内「通知中心/收件箱」组件、未读列表、批量操作、端点管理界面、桌面通知中心、桌面深链注册与 App Links 配置。27 只定义渠道能力与应用内面板可达 `Seen`（D3 L285），没有定义该面板本身。

### 2.5 需要推送给客户端的事件/快照字段

- 事件：`notify.attempt_failed`、`notify.parked`、`notify.expired`、`notify.acked`（27 D10 L549）。这是模块给出的全部 notify 事件名；没有 `notify.created`/`notify.superseded` 的显式事件，需要 30/31 决定是否补或从 `notify.status/list` 拉取。
- RPC：`notify.status`、`notify.list`、`notify.audit`、`notify.verify`、`notify.ack`（D10 L548）；持久 replay + `since`（接口表 L1074 行）；无 daemon 时仅本机，RPC 失败不影响 outbox。
- `notify.status` 至少应含：outbox 行状态、尝试列表、`next_attempt_at`、最后错误分类、ack 水位/链接状态（D10 L547）。
- 客户端到 notify：`capability()`（渠道最大等级、是否支持动作/回执、幂等能力、标题/正文上限）、`send` 一次、`ack(notification_id, kind)`；adapter 不重试（接口表 L1073 行）。
- 列表/详情字段：`NotificationRecord` 全字段、`RecipientProjection`、`OutboundMessage.actions`（外部只有 `Open`；`Approve/Deny` 仅应用内，类型 L1007）、`Endpoint`、`ChannelCapability`、`AckWatermark`、`LinkResolution`、`AuditRecord`。
- 启动摘要：未读终局数、待审批数、失败项数、入口链接；本身是一条 outbox 行（D13 L668）。
- 多端收敛：在线 event feed 广播 ack/supersede；离线 `since_seq`；本机 TUI 无推送时按输入/焦点回归/下一回合拉取（D9 L513）。30/31 必须按「拉取 + 事件补偿」设计，不得只做推送。
- 投影：Internal 才可含 Work 标题、Run 状态、决定、风险、截止、仓库相对路径、evidence id/摘要；Public 只含脱敏标题、一行摘要、决定、截止、只读链接（D8 L471–472）。客户端不得自行把 Internal 字段放进外部渠道。

### 2.6 与其他模块的 UI 矛盾或空白

- **TUI 的双重身份**：27 把 TUI/OSC 定义为渠道（最大 `Accepted`，终端是否显示不可证，D3 L280），同时把「应用内通知面板」定义为可达 `Seen`（D3 L285）。TUI 里同一条通知，何时算 OSC 渠道的 `Accepted`、何时算应用内面板的 `Seen`，没有规则。30 必须明确：OSC 写入不等于 `Seen`；只有面板打开/标记/处理才写 ack。
- **没有通知中心对象模型**：`ChannelKind::InApp`、`RecipientProjection`、`AckWatermark` 存在，但没有 inbox 列表项、分组、未读计数、批量已读/忽略、端点管理的 UI 契约。30/31 需要新设计，不能从 27 直接抄组件。
- **桌面接入未定义**：D11 L593 说「桌面壳通过 sidecar 订阅」，L594 说桌面原生通知由 desktop 壳实现 adapter，但没有 sidecar 的事件名、订阅协议、重连/补齐、App Links/PKCE 注册；31 必须补。
- **审批载荷不统一**：27 的审批通知携带 `approval_id`、`args_digest`、`policy_version`、TTL（接口表 L1065 行），`IntentKind::DecisionRequired` 只有一个通用 kind；28 的 merge/split 审批绑定 `request_key + 成员版本 + watermark`（28 D13 L333），29 的不可逆效应审批绑定 `(effect_id, intent_digest, approval_id)`（29 D12 L496）。TUI/桌面若只做一个审批面板，需要统一渲染与失效字段，27 没有给。
- **深链覆盖面不足**：27 的链接只到 `w/{work_uid}/r/{run_id}`（D7 L428），无法定位连接器安装/凭据页、portfolio 冲突、模型决策详情；30/31 要么扩展路由（需版本化），要么明确这些只能应用内导航。
- **`Forbidden` 与 28 的「无权限」显示冲突**：27 D7 L436 要求 `Forbidden` 不泄露标题、内容、是否存在；28 D10 L287 要求悬空组显示「缺失/无权限」。两者可以共存（portfolio 显示「无权限」但不说存在性），但 27/28 没有给统一可见性策略。
- **通知与「实时」期待**：27 D9 L513 明确 TUI 无推送时靠输入/焦点/回合拉取；用户可能期待实时未读，UI 需要显示「上次同步」或类似状态，27 没有规定。
- **connector-lifecycle → notify 的契约是单向的**：27 接口表 L1078 定义 connector 断开 → `ChannelUnavailable` park，但 29 全文没有提 notify；29 的断开需要通知受影响 Work，却没有 `NotificationIntent` 映射。
- **外部投影字段不足**：27 Public 白名单没有模型能力标签、portfolio 关系、连接器健康字段；这些模块要求用户可见的状态无法通过外部渠道表达，只能应用内看。

---

## 3. 模块 28：Work portfolio

### 3.1 用户可见对象

| 对象 | 关键字段 / 状态 | 生命周期 |
|---|---|---|
| `PortfolioSnapshot` | `schema_version`、`scope`、`watermarks: BTreeMap<LedgerKey,u64>`、`computed_at_ms`、`works`、`relations`、`claims`、`dependencies`、`incomplete: Vec<ReadGap>`（类型 L572–582；D11 L298） | 按 `work_uid` 聚合；可全量重建；增量与全量同 watermark 字节一致（D11 L302） |
| `WorkPortfolioNode` | `work_uid`、展示用 `work_id`、`owner`、`state`、`tip_run`、`acceptance_subject`、`reference_only`、`detached`、时间等；每字段带 `source` watermark（D11 L297；类型 L557–569） | 只展示最小字段；不复制 objective/evidence 全文 |
| `ReadGap` | `scope`、账本、原因（不可读/无权限/损坏/stale）（类型 L585–589） | 任一 scope 不可读、watermark 前进、claim 未完成 → `incomplete`；相关冲突查询 `Unknown`（D11 L298） |
| `WorkRelation` | 成对反向词表；`source`（declared/observed/derived）、`state`（proposed/confirmed/refuted/stale/historical）、`valid_from/until`、`binding`、证据（D2 L152–156；类型 L451–491） | 版本/对象/成员变化置 stale；不自动改 Work 状态 |
| `ResourceClaim` / `ClaimWitness` | `ObjectKey`、`mode`（NL/IS/IX/S/SIX/X）、`intent`、`holder`、`domain`、`version`、`state`、`lease_until`（D3 L174；类型 L428–445）；witness 附 claim 对（类型 L540–546） | 同一 Work 同一 `(key,intent)` 只一个 active；转移需显式 `TransferClaim`；归档释放 active claim（D10 L286） |
| `OverlapVerdict` | `Compatible`、`Conflict{witnesses}`、`MergeCandidate{reason,members}`、`Unknown{missing}`（D4 L186–190；类型 L532–537） | 每次一致快照计算；`Unknown` 默认 serialize |
| `DependencyBinding` / `DependencyEligibility` | `dependent`、`upstream`、`required`（AcceptedSubject/Artifact digest/AnyAccepted）、`on_missing`、`binding`（D5 L203）；eligibility：`Satisfied/Pending/Invalidated/Blocked/Unknown`（D5 L205–211） | 每次下游 Run 开始/准入/验收前重算；不自动改生命周期 |
| `ConflictConstraintSet` | `watermarks`、`exclusions`、`dependencies`、`merge_candidates`、`incomplete`（D12 L309 附近；类型 L592–599） | 只给调度器约束；**没有** priority/rank/eta/victim/blocked/pause（D12 L311） |
| `PortfolioCommand` | `DeclareRelation`、`RetractRelation`、`DeclareClaim`、`ReleaseClaim`、`TransferClaim`、`SetPin`、`SetDeadline`、`ArchiveWork`、`UnarchiveWork`、`RequestMerge`、`RequestSplit`（类型 L739–751） | 每命令带 `request_key`；同 key 不同 payload → `RequestKeyConflict`（D14 L349） |
| Pin / Deadline / DisplayGroup / SavedFilter | per-principal 覆盖层，存 `kiana.portfolio_user_state`（D10 L284–287；D14 L347） | pin 只作调度器用户意图；deadline 是建议值，过期不自动取消/降级/计失败；组允许悬空 |
| `MergeRequest` / `MergePlan` / `ComposedCandidate` | 成员、base revision、merge order、`compose_tree_hash`（D7 L237–241；类型 L635–661） | 任一成员/base 变化 → 整批 `Superseded`；unmerge 置 historical |
| `SplitRequest` / `InheritanceSnapshot` | 父版本、objective、constraints、acceptance、confirmed_facts、decisions、open_questions（D8 L255–257；类型 L680–689） | 子 Work 新 uid + `split_from`；父归档；unsplit 有条件 |
| `Approval` | `principal`、`member`、`request_key`、`bound_versions`、`approved_at`（类型 L698–705） | 绑定 `request_key + 成员版本 + watermark`；任一漂移即失效（D13 L333） |

### 3.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 是否需确认 |
|---|---|---|---|---|
| `/work relate` / `unrelate` | 声明/撤回关系；关系是声明，不自动改 Work 状态（D2 L156） | 对声明者 Work 有权限 | 同一 `(kind,from,to)` 有效关系唯一，重复返回已有（D14 L349）；跨 owner 互反默认 proposed（D2 L154） | 否（声明类） |
| `/work claim` / `release` | 声明/释放资源 claim；同一 `(key,intent)` 一个 active（D3 L176） | 对 Work 有权限 | 重复声明幂等；无法解析对象 → `Unresolved` + `Unknown`（D3 L177） | 否 |
| `/work transfer`（类型命令） | 显式转移 claim 并留审计（D3 L176） | 双方授权/策略 | 不能隐式转移；跨 owner 需确认 | 建议确认（模块未规定） |
| `/work pin` / `unpin` | per-principal 有序 pin；只作调度器用户意图，不绕过 claim/依赖/状态（D10 L284） | 对 Work 有读权限；跨 owner 只读 | unpin 幂等；pin 不等于焦点（D10 L291） | 否 |
| `/work deadline` | 设置 `due_at` 建议值；调度器决定是否采纳（D10 L285） | 对 Work 有权限 | 过期不自动取消/降级/计失败 | 否 |
| `/work archive` / `unarchive` | 账本命令；保留全部记录、可恢复、不删除（D10 L286） | 无活跃 Run；无未完成 merge/split 作为源/父（L286） | 归档释放 active claim；不级联删除 | 建议确认（高风险） |
| `/portfolio status` / `conflicts` / `explain` | 查看快照、冲突、解释（P2 L834） | 读权限 | 只读；`incomplete` 必须显示 | 否 |
| Request merge | 生成 `MergeRequest`，需成员 owner 同意或策略审批（D13 L329–333） | 成员均终态、无活跃 Run、无未完成 merge/split、调用者有授权（D7 L237） | 审批绑定 `request_key + 成员版本 + watermark`；漂移即失效（L333） | 是，owner 同意/审批 |
| Request split | 生成 `SplitRequest`；子 Work 写范围两两不相交、各自独立验收（D8 L255） | 父无活跃 Run；满足深度/数量上限（L258） | 父同事务归档；unsplit 需子 Work 未 accepted 且无不可逆副作用（L260） | 是，审批 |
| unmerge / unsplit | 文档描述为可恢复操作（D7 L244；D8 L260），但 `PortfolioCommand` 枚举没有 `Unmerge`/`Unsplit`（类型 L739–751） | 见上 | **命令面缺口**：UI 无法通过统一命令触发，只能依赖未来扩展或人工账本操作 | 是 |
| 确认/否决 merge/split 审批 | 由 human-attention/审批面板承载；portfolio 只给请求与版本绑定（接口表 L756–776） | 审批人权限 | 任一成员/base 漂移即失效；跨 owner 同意分别记账（D13 L333） | 是 |
| 修改分组/保存过滤 | DisplayGroup/SavedFilter 覆盖层，不级联删除，允许悬空（D10 L287） | per-principal | 组不是授权（D11 L299） | 否 |

关键并发规则：所有写操作校验 principal 对 Work 的权限，`work_uid` 不是 capability（D10 L288）；`request_key` 唯一索引，同 key 不同 payload 返回 `RequestKeyConflict`（D14 L349）；快照使用前必须校验 watermark 未前进，前进则重读（D1 L142）；`unknown` 默认 serialize，override 需 `RiskAccepted` 绑定 watermark 且不持久化为默认（D4 L190）；不提供 force-unlock（D9 L274）。

### 3.3 前台必须遵守的硬规则

- **28 D1 L138–143**：Work 生命周期/验收/activeRun/Run 归属只来自 owner 的 `WorkRecord`/journal；关系/claim 只写声明者账本；不设全局可写关系库；读模型只做投影。UI 不得把快照当第二事实源。
- **28 D2 L152–156**：关系是带来源与有效期的成对词表，不是状态迁移；只有 `observed`/`confirmed` 参与执行门禁，`proposed` 只提示；关系不自动改 Work 状态；版本变化置 stale。
- **28 D3 L165–177**：规范化 `ObjectKey`；同一 Work 同一 `(key,intent)` 只一个 active claim；无法解析 → `Unresolved` + `Unknown`；不静默丢弃。
- **28 D4 L186–192**：冲突四态；`Unknown` 默认 serialize；没有声明不等于独立；`observed_writes` 与声明求并，越界 `ClaimEscalated`；不追杀死当前 Run（取消必须显式 `CancellationToken`），阻止新 Run。
- **28 D5 L203–213**：依赖绑定上游验收产物版本；eligibility 每次重算；portfolio 不直接改下游 `WorkLifecycle`；默认 `on_missing=Wait`；`NeedsReplan` 需显式选择。
- **28 D6 L222–227**：`blocked` 不入库，是 `(snapshot,candidate)` 纯函数；声明时 DFS 环检测；观察环先 `SuspectedCycle`；不把超时当死锁；快照不完整 → `Unknown`，只显示并请求修复；victim/优先级归调度器。
- **28 D7 L235–244**：merge = 新 `work_uid` + `merged_from`；原 Work 不删不改；Run 不迁移（W5）；objective/constraints/acceptance 由 `MergeRequest` 明确给出；成员需终态/无活跃 Run/无未完成 merge/split/owner 同意；`ComposedCandidate` 任一变化整批 `Superseded`；预算不自动合并。
- **28 D8 L252–261**：split = N 个新 Work + `split_from`；父同事务归档；`InheritanceSnapshot` 必带；子写范围两两不相交、独立验收；Run 从零；深度/数量上限；unsplit 有条件。
- **28 D9 L269–275**：同一对象先比版本；PR 必须同时绑 head/base；force-push 即 stale；claim 是准入约束不是执行锁；读取到派发前的 TOCTOU 由调度器重读，变化即 `Superseded`。
- **28 D10 L284–288**：pin 是 per-principal 有序覆盖层，只作调度器用户意图；deadline 是建议值；archive 是账本命令，要求无活跃 Run/无未完成 merge/split，保留记录可恢复，释放 active claim；DisplayGroup 允许悬空并显示「缺失/无权限」，不级联删除；所有操作校验权限，`work_uid` 不是 capability。
- **28 D10 L291**：UI 必须明确区分「置顶」和「切换当前 Work」；焦点仍由 `/work use` 控制。背景通知不得改焦点。
- **28 D11 L297–302**：快照按 `work_uid` 聚合，节点只留展示最小字段，每字段带 source watermark；`incomplete` 表示不可读/watermark 前进/claim 未完成；`as_of_seq` 只是摘要，不能伪造全局序号；分组是派生视图不是授权；悬空组显示 dangling；租户/principal 分区；claim 只暴露 `(key,mode,work_uid,domain,version)`；不复用 `WorkGraphSet`；全量/增量同 watermark 字节一致。
- **28 D12 L311–315**：`ConflictConstraintSet` 故意没有 priority/rank/eta/victim/blocked/pause；调度器算优先级；UI 不得从快照顺序、pin 或组推断优先级。
- **28 D13 L329–333**：只给 `reference_only/queue/merge` 建议；merge 需成员 owner 同意；审批绑定 `request_key + 成员版本 + watermark`，任一漂移即失效；跨 owner 同意记录在成员各自账本。
- **28 D14 L345–351**：账本 v3 加字段；v2→v3 加字段迁移、一次性备份、回滚；用户覆盖层独立；所有落盘/协议/模型 JSON 走 `kiana-json`；`request_key` 唯一；快照/事件 schema 版本化 `portfolio.snapshot.v1`、`portfolio.event.v1`，未知版本 fail-closed。

### 3.4 模块已写的 TUI/desktop/interactive 落地条目

模块 28 没有桌面组件设计，但给了明确的 TUI 命令与片段落点：

> 「`crates/kiana-session/src/agent_session/work_api.rs`：`/work relate|unrelate|claim|release|pin|unpin|deadline|archive|unarchive`。」（28 P1 L825）

> 「`crates/kiana-config/src/settings/portfolio.rs`（新）：`enabled`、`enforce_admission`（默认 false，直到调度器落地）、`unknown_policy = serialize`、`merge_requires_approval = true`、`max_relations_per_work`、`max_split_children`、`max_split_depth`。」（28 P1 L826）

> 「暂不改变 `work_context.rs` 的焦点语义；只在 `/portfolio status` 展示。」（28 P1 L827）

> 「`crates/kiana-session/src/work_context.rs` 增加可选 `<work-portfolio>` 片段（≤8 项，只放指针/状态/冲突，不注入证据正文）；不改变 `kiana.work.focus`。」（28 P2 L833）

> 「`/portfolio status|conflicts|explain`；`enforce_admission` 打开后，`Unknown` 默认串行。」（28 P2 L834）

> 「审批接入 human-attention，绑定 `request_key + 版本 + watermark`。」（28 P3 L841）

接口表：

> 「| context-compiler | `PortfolioSnippet`（≤8 个相关 Work 的指针 + 状态 + 冲突提示，带 watermark） | 当前 Work、焦点、请求上下文 | 注入旧 Work 的原文/证据全文；绕过版本有效性 |」（28 接口表 L761 行，列 2 为输入、列 4 为禁止）

> 「| conversation-focus | 相关 Work 的只读提示 | 当前焦点/`/work use` 状态 | 改变焦点、切换当前 Work |」（28 接口表 L762 行）

> 「conversation-focus：pin 不是焦点，焦点仍由 `kiana.work.focus` 与 `/work use` 控制；portfolio 不写 `work_context.rs` 的 checkpoint，只在需要时追加只读片段。」（28 接口表后补充 L776）

测试：

> 「`kiana-session/tests/work_context_portfolio.rs`：`<work-portfolio>` 只包含有效/当前关系，stale 不注入；焦点 marker 不变；长度上限生效。」（28 集成测试 L873）

现状：「用户只有 `/work use` 焦点，没有 pin/deadline/archive/merge/split 命令」（28 现状 L794）。模块没有定义桌面 portfolio 视图、TUI 可视化列表、冲突详情面板或审批绑定展示方式。

### 3.5 需要推送给客户端的事件/快照字段

- 快照：`portfolio.snapshot.v1`（D14 L351）。至少含 `schema_version`、`scope`、`watermarks`、`computed_at_ms`、`works`、`relations`、`claims`、`dependencies`、`incomplete`。
- 事件：`portfolio.event.v1`（D14 L351），具体事件类型未列出。必须补的事件至少有：关系声明/撤回、claim 声明/释放/转移、`ClaimEscalated`（D4 L192）、merge/split 请求与状态、archive/unarchive、pin/deadline 变更、审批失效（版本/watermark 漂移）。
- 节点字段：`work_uid`、展示 id、owner、state、tip run、acceptance subject、reference/detached、时间、每个字段的 source watermark（D11 L297）。
- 关系字段：kind + 反向名、source、state、valid_from/until、binding、evidence locator（D2 L152–153）。UI 必须能区分 `proposed/confirmed/refuted/stale/historical` 与 `declared/observed/derived`。
- claim 字段：只暴露 `(key,mode,work_uid,domain,version)` 最小元数据（D11 L300）；冲突见证用 `ClaimWitness`（类型 L540–546），不暴露 objective/证据。
- 依赖字段：binding 类型、required digest/selector、eligibility、缺失策略、`NeedsReplan`/`BudgetHeld`/`CompensationPending` 等 typed 原因（D5 L205–211）。
- 约束集字段：`watermarks`、`exclusions`、`dependencies`、`merge_candidates`、`incomplete`；**没有** priority/rank/eta/victim/blocked/pause（D12 L311–315）。
- 审批字段：`request_key`、成员 `work_uid`/版本、watermark、`approval_id`、有效期；UI 必须显示「任一漂移即失效」（D13 L333）。
- 覆盖层字段：pin 顺序、deadline、display group、saved filter；组可含 dangling `work_uid`，显示「缺失/无权限」（D10 L287）。
- 完整性字段：`incomplete` 的 scope 与原因；UI 必须显示「数据不完整」并禁止据此自动判断冲突（D6 L226、D11 L298）。
- 客户端不得从快照顺序或分组推断优先级、阻塞或 victim；这些只属于调度器（D12 L311–315）。

### 3.6 与其他模块的 UI 矛盾或空白

- **28 与 27**：28 的 merge/split/archive 审批需要通知，但 27 的 `IntentKind` 没有 portfolio 类；`NotificationIntent` 只带 `approval_id`/`args_digest`/`policy_version`（27 接口表 L1065 行与字段契约 L1081），无法携带 `request_key` 与成员版本 map。审批漂移后通知如何墓碑/失效，双方都没有定义。
- **28 与 27**：28 的 `PortfolioSnapshot`/`portfolio.event.v1` 没有对应的 `notify.*` 事件或 RPC 读模型；TUI/桌面如何订阅 portfolio 变化未定义。
- **pin / 焦点 / 深链预选三者关系**：28 D10 L291 说 pin 不是焦点、焦点由 `/work use` 控制；27 D7 L441 说打开通知可预选 Work 但不自动切焦点；26/28/29 都没有定义「预选」在 UI 上的状态（高亮？侧栏？）。30/31 需要三态：当前焦点、预选/待确认、仅置顶。
- **28 与 29 的 blocked 冲突**：28 D6 L222 明确 `blocked` 不入库，是纯函数；29 D17 L649 要求把受影响 Work 标为 `Blocked { reason: ConnectorDisconnected }`。如果 29 的 Blocked 是 WorkLifecycle 状态、28 的 blocked 是准入谓词，UI 需要两个不同徽标；如果两者同名，会违反 28 的单一权威。30/31 必须请 28/29 澄清，不能自行合并。
- **28 与 27 的可见性冲突**：28 D10 L287 要求悬空组显示「缺失/无权限」；27 D7 L436 要求 `Forbidden` 不泄露存在性。UI 可以显示「无权限」但不显示标题/计数，但需要统一策略；目前没有。
- **28 的「冲突」是建议不是执法**：`enforce_admission` 默认 false，直到调度器落地（P1 L826）；UI 若把 `conflicts` 显示成「已阻止」就是撒谎。模块没有给「建议/已强制」的 UI 状态。
- **28 的命令面缺 unmerge/unsplit**：D7/D8 描述可逆，但 `PortfolioCommand` 没有对应命令（类型 L739–751）。UI 无法提供「撤销合并/拆分」按钮；需要 28 扩展命令或 30/31 明确暂不支持。
- **28 没有桌面读模型**：`PortfolioSnapshot` 是 session 侧构建，28 没有 RPC/事件协议；31 若通过 sidecar 订阅，需要新增 `portfolio.*` 方法与版本协商，28 未覆盖。
- **分组不是授权**：D11 L299 明确；但 UI 用分组展示时容易让用户以为组内可见=有权限。30/31 需要在组头显示权限/完整性提示。

---

## 4. 模块 29：连接器生命周期（connector-lifecycle）

### 4.1 用户可见对象

| 对象 | 关键字段 / 状态 | 生命周期 |
|---|---|---|
| `ConnectorInstallation` | `installation_id`、principal、`connector_id`、`external_account_id`、`display_login`、`scopes_granted`、state、时间（类型 L786–796） | `Uninstalled → Pending → Active / NeedsReauth / Disconnected / Revoked`（状态机 L1098–1118） |
| `CredentialRecord` | 每 installation 一个；`state`、lease、`refreshing_intent`、`rotation`、失败信息（类型 L805–815） | `Active → Refreshing → Active`；definitive 失败 → `NeedsReauth`；网络/5xx/429 → `Unconfirmed` 或继续旧 token；`NeedsReauth` 只能由新 `BindingSession` 清除（D2 L159–165） |
| `BindingSession` | 状态 `Pending/Authorized/Failed/Cancelled`；600 秒 TTL；绑定 principal+connector（D5 L258；类型 L858–874） | 跨副本无状态；过期即失败；授权码一次性 |
| `WorkGrant` | `grant_id`、`work_uid`、`installation_id`、`actions`、`resource_scope`、`expires_at`、`approval_id`、`epoch`、`revoked_at`（类型 L837–847） | Work 结束/归档递增 epoch、停止续期、撤销；不删除 installation（D1 L140–144；D3 L199） |
| `CapabilityGrant` | 时间盒扩权，默认 1 小时、硬上限 24 小时，必须绑 `approval_id` 与具体 action/resource（D6 L288） | 到期失效；只记录 requested/granted scope 并集与来源 |
| `DerivedCredential` / `SecretHandle` | handle、`work_uid`、`installation_id`、`audience`、`expires_at`、`grant_epoch`（类型 L849–856） | TTL ≤15 分钟；Worker 永远看不到明文（D3 L199） |
| `ConnectorHealth` | `Healthy/Degraded/Paused/Blocked` + 原因/`retry_at`/观测时间（类型 L949–962） | 连续失败才降级；半开探测；恢复需一次成功（L1334 附近） |
| `ConnectorError` | `NeedsUserAuth{connector_id,account_hint,missing_scope,resource}`、`InsufficientScope`、`RateLimited{scope,retry_at}`、`QuotaExceeded`、`Revoked`、`Banned`、`Unavailable`、`Unconfirmed{effect_id,deadline}`、`PermanentConfig`、`Cancelled`、`Internal`（类型 L968–1010） | `Display` 必须脱敏（L1013） |
| `SubscriptionRecord` | 独立于凭据；状态 `Active/Expiring/ReauthorizationRequired/Missed/Deleted/Unknown`；`expires_at`、`renew_at`、`last_cursor`、`unknown_since`（类型 L901–920） | 剩余寿命 1/3 或到期前 24h（取早）+ jitter 续订；`reauthorizationRequired` 暂停依赖 Work；missed 增量 resync；删除写健康事实并重注册（D14 L554–560） |
| `EffectJournalEntry` | `effect_id`、`intent_digest`、state、`external_id`、`response_digest`、attempt、deadline、lease（类型 L922–937） | `Intent → Sent → Confirmed / Unconfirmed / FailedDefinitive / Compensated / NeedsManualReconciliation`（D11 L445；L1098–1118） |
| `EffectClass` | `ReadOnly/Idempotent/Compensable/Irreversible/Unknown`（Unknown 按 Irreversible）（D12 L486；类型 L763–769） | 不可逆动作预审批、单次、人工对账；可补偿动作 saga；不可逆永不自动补偿 |
| `AttentionItem`（29 产生） | `reason`、`effect_digest`、`risk`、`expires_at`（接口表 L1126） | 安装/step-up/不可逆效应/断开/供应商事件；审批结果绑 `approval_id` |
| `ConnectorStatusProjection` | 健康、需重连、暂停到何时、未知事实（接口表 L1127） | PM 只读；看到 typed blocker，不看到 token/refresh 细节 |
| 审计/安全事件 | 安装、同意 scope、scope 变化、刷新失败、撤销、断开、异常访问（新 IP/ASN、scope 变化、外部写激增、连续 401/403）（D17 L649） | 保留可导出；高风险操作审计 |

### 4.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 是否需确认 |
|---|---|---|---|---|
| 安装/连接 | OAuth authorization code 或 device code/API key；PKCE S256、随机 state、精确 loopback `http://127.0.0.1:{port}/callback`；只允许 127.0.0.1（D5 L258） | 用户登录；principal+connector 绑定；无嵌入 WebView | BindingSession 600 秒、跨副本无状态；授权码一次性 | 是，用户同意 scope |
| 重新认证 | `NeedsReauth` 只能由新 `BindingSession` 清除（D2 L159） | 已有 installation；用户在场 | 刷新单写者 lease；401 只允许一次受控刷新（D2 L161–167） | 是 |
| step-up 扩权 | `insufficient_scope` 且动作确需更大 scope 时新开 `BindingSession`；`CapabilityGrant` 默认 1h/硬上限 24h，绑 `approval_id` + action/resource（D6 L288） | 具体动作/资源；审批 | 不能撤销单个 Work 的 provider scope；本地 `WorkGrant` 才是撤销单位（D6 L292） | 是，审批 |
| 批准不可逆效应 | 审批显示 effect 摘要、目标、不可逆标记、证据；默认拒绝；高风险二次确认（D12 L512）；绑定 `(effect_id, intent_digest, approval_id)`，一次性、带过期（L496） | 有审批权限；effect 尚未执行 | 参数变化即新 effect + 重新审批；同一 effect 一个 in-flight（D11 L453） | 是，默认拒绝 + 二次确认 |
| 确认/对账 `Unconfirmed` | 用户确认后转 `Confirmed`/`NeedsManualReconciliation`（测试 T16 L1273）；UI 明确提示「可能已发生」（D11 L468） | 有 Work/效应查看权限 | 不自动补偿不可逆；不换 key 重试 | 建议二次确认（模块未规定） |
| 断开 installation | `disconnect(principal, connector, account)`：递增所有 grant_epoch、本地立即拒绝、尽力 provider revoke、删除订阅、受影响 Work 标 Blocked 并通知、保留审计（D17 L649） | 高风险操作；显示影响范围 | 不静默杀 Work；可先暂停、导出/接管（L661） | 是，高风险二次确认（L663） |
| 只断开某个 Work | D17 L661 说「用户可选择『只断开这个 Work』或『断开整个 installation』」，但 `disconnect` 签名只有 installation 级（D17 L649） | **接口未定义** | — | — |
| provider 控制台撤销 | provider revoke 失败时记录 `revoke_pending` 并提示用户手动撤销；不声称已撤销（D17 L662） | 用户到 provider 控制台 | 本地立即失效；provider 侧可能仍有效直到过期（R1 L1332、L1353） | 否（外部动作） |
| 全局 kill switch | 按 connector/版本强制短 TTL、要求重新认证、审计窗口内动作；不等待供应商通知（D17 L649） | 运营/安全权限 | 分级、灰度、可回滚、审计谁触发（L666 附近） | 是（高风险） |
| 导出审计 | 显示受影响 Work、订阅、最后使用时间；提供审计导出（D17 L663） | 权限 | 只读 | 否 |
| 用户显式重试 | 用户发起的单次动作可插队，但仍受限流（L426） | 动作允许 | 不受后台重试预算约束（L426） | 否 |

### 4.3 前台必须遵守的硬规则

- **29 D1 L132–144**：凭据主键 `(principal_id, connector_id, external_account_id)`；一个 principal 可多外部账号；Work 只绑定一个 installation；跨 Work 复用需 `WorkGrant` 显式授权；Work 不拥有 refresh token、不直接持 access token；Work 结束/归档只撤销 `WorkGrant`、停止派生、递增 `grant_epoch`，不删除 installation；只有用户显式 disconnect 才删除；不提供系统 token 回退。
- **29 D2 L159–167**：每 installation 一个 `CredentialRecord`/状态机；刷新是带 lease/fencing 的单写者；definitive 失败 → `NeedsReauth`；网络/5xx/429 → `Unconfirmed` 或继续旧 token；`NeedsReauth` 只能由新 `BindingSession` 清除；401 只允许一次受控刷新；崩溃且 `rotation=true` 默认 `NeedsReauth`。
- **29 D3 L199**：Work 只拿 `WorkGrant` + `DerivedCredential` handle，TTL ≤15 分钟，带 `work_uid`/`installation_id`/`audience`/`grant_epoch`；Work 结束递增 epoch、停止续期、关闭 Work 创建的订阅、尽力撤销 provider 侧 token；Worker 永远看不到明文。
- **29 D4 L227–231**：每次效应尝试做关系元组 `(principal_id, work_uid, installation_id, resource, action)` 检查；401/403 后强制重查；私有资源 actor==owner；不得回退 installation token；按 grant_epoch 缓存，epoch/Work 状态变化立即失效。
- **29 D5 L258–264**：BindingSession 600 秒；PKCE S256、随机 state、精确 loopback、只允许 127.0.0.1，不允许通配/自定义 scheme；系统浏览器或应用内标签，禁止嵌入式 WebView；授权码一次性；会话绑定 principal+connector；同意范围记录为安全事件。
- **29 D6 L288–292**：默认最小 scope；时间盒扩权默认 1h/硬上限 24h，必须绑 `approval_id` 和具体 action/resource；`insufficient_scope` 只在动作确需更大 scope 时新开 BindingSession step-up；记录 requested/granted scope 并集与来源；不能撤销单个 Work 的 provider scope，本地 `WorkGrant` 才是撤销单位。
- **29 D7 L316–322**：先验原始字节再 JSON 解析；按 manifest `SignatureSpec`；HMAC 常数时间比较；拒绝 SHA1/弱算法；时间戳容忍默认 300 秒；验签后持久化原始字节与 digest，先 durable append 再返回 2xx/202；handler 内不做外部写。
- **29 D8 L351–356**：两层去重（投递层 `(installation_id, delivery_id)` 30 天；业务层 `(connector_id, external_object_id, event_type, event_version, payload_digest)`）；完成声明 `(delivery_id, work_uid, effect_id)` 一条 claim，TTL 大于最大执行时间；一个 delivery 可 fan-out 多 Work，各 Work 独立 claim，无全局 processed 标记。
- **29 D9 L384–388**：`provider_event_time` 与 `received_at` 分离；per-subject watermark；早于 `watermark - allowed_lateness`（默认 5 分钟）为迟到，不丢弃，标 `Unknown { since: T }` 并触发 resync；不重写已确认外部效应；只有 provider 单调序号才用序号。
- **29 D10 L412–422**：`RateGovernor` 按 installation/workspace/method token bucket；读 `x-ratelimit-remaining/reset`、`Retry-After`；hold 上限 3600 秒；secondary limit 对该 installation 所有 resource；half-open 只放一个探测；`RetryPolicy` full-jitter，最多 3 次尝试（含第一次），重试预算 <10%；非幂等外部写在 EffectJournal 外不自动重试；429/limit → `ConnectorError::RateLimited { retry_at, scope }`，Work 进入带 `resume_at` 的暂停不是失败；熔断 30 秒窗口错误率 >50% 且样本≥20，半开探测 1 个请求。
- **29 D11 L443–453**：`EffectJournal` 状态 `Intent → Sent → Confirmed | Unconfirmed | FailedDefinitive | Compensated | NeedsManualReconciliation`；`effect_id = SHA-256(domain || work_uid || effect_slot || intent_digest)`；effect_slot 是稳定逻辑动作 id 不是 tool_call_id；参数变 → 新 effect_id → 不可逆需重新审批；发起网络前写 Intent，写失败不执行；Sent 记 request_digest/provider_key/attempt；成功 Confirmed 记 external_id/response_digest；超时/网络错误 Unconfirmed 不是 Failed；每 effect_id 同时只允许一个 in-flight；恢复先反查，provider key 仍在窗口用同 key 重发，否则标 Unconfirmed 人工对账；永远不生成新 key 重试；与模块 20 的 dispatch_id 关联；L468 要求在 UI 中给出「可能已发生」的明确提示。
- **29 D12 L486–496**：`EffectClass` 四分类 + `Unknown`（按 Irreversible）；不可逆动作审批绑定 `(effect_id, intent_digest, approval_id)`，一次性、带过期；参数变化即新 effect + 重新审批；可补偿动作注册补偿 action 自身带幂等键、逆序执行，补偿失败 `NeedsManualReconciliation` 并通知；不可逆永不自动补偿；L512 要求审批显示 effect 摘要、目标、不可逆标记、证据，默认拒绝，高风险二次确认。
- **29 D13 L526**：每个等待外部状态有 `WaitState { deadline, reason, next_action }`，`next_action` 只能是 `Query|ResendSameKey|AskUser|Resync`；默认 deadline：OAuth 安装 600 秒、webhook 处理 5 分钟、外部效应确认 30 分钟、订阅续订提前 24 小时、stale run 对账 1800 秒；sweeper 每 60 秒（jitter）扫 lease/Sent/Expiring/Pending，转 `Unconfirmed`/`Unknown`，创建 attention item，不自动取消 Work。
- **29 D14 L554–560**：`SubscriptionRecord` 独立于 `CredentialRecord`；状态 `Active/Expiring/ReauthorizationRequired/Missed/Deleted/Unknown`；剩余寿命 1/3 或到期前 24h（取早）+ jitter 续订；`reauthorizationRequired` 暂停依赖 Work 并要求重连；missed 标 `unknown_since` 并从 `last_cursor` 增量 resync；删除写健康事实并重新注册。
- **29 D15 L581–588**：`ConnectorManifest` 含 connector_id/SemVer/上游 repo/commit/content hash/manifest_hash/AuthSpec/WebhookSpec/EffectSpec/限流/订阅/签名能力；加载校验 hash；未知字段/能力 fail-closed；新 Work 用新版本、运行中 Work 固定旧版本直到重启/显式升级；变更 EffectClass/scope/webhook 签名/新增不可逆 action → 旧审批失效；审批绑定 manifest_hash。
- **29 D16 L615–625**：存储 `<agentDir>/connectors/<principal_hash>/<connector_id>/<account_hash>.json`，0600、原子写、跨进程锁复用 `AuthStorageBackend::with_lock`、kiana-json、未知字段保序回写、schema_version；v1 优先 OS keychain，不可用 0600+警告；Worker 只拿 `SecretHandle`；`mcp-auth.json` 一次性迁移、按 principal 分区重写、备份 `.bak.<ts>`、旧键只读别名；凭据地板包含 `connectors/` 与 `mcp-auth.json`，bypass 不得关闭地板；`ReadOnlyAuthStorage` 绝不创建文件/绝不执行 `!command`。
- **29 D17 L649–663**：`disconnect` 递增所有 `grant_epoch`、本地立即拒绝、尽力 provider revoke、删除/停止订阅、受影响 Work 标 `Blocked { reason: ConnectorDisconnected }` 并通知、保留审计；安全事件记录安装/同意 scope/scope 变化/刷新失败/撤销/断开/异常访问；全局 kill switch 按 connector/版本；不静默杀 Work，可先暂停、摘要、导出/接管；provider revoke 失败记 `revoke_pending` 并提示手动撤销，不声称已撤销；显示受影响 Work/订阅/最后使用时间，提供审计导出，高风险二次确认。
- **29 L1013**：`ConnectorError` 的 `Display` 必须脱敏，不能输出 token/refresh/授权码/完整地址。
- **29 L1146–1148**：凭据不跨接口；`WorkGrant`/`DerivedCredential`/`ConnectorStatusProjection` 是唯一跨模块形态；取消沿调用链显式传递；本地授权是最终判定（GrantEvaluator → RateGovernor → provider）。
- **29 R1 L1332 / L1353**：必须在 UI 明示「provider 侧可能仍有效直到过期」；「本地已经断开」不等于「外部世界已经不能再用」。
- **29 架构边界 L24 / L203**：Work 隔离不能只落在 prompt 或 UI 上；UI 不是授权/隔离的执行点。前台只能展示本地判定，不能声称替代服务端检查。

### 4.4 模块已写的 TUI/desktop/interactive 落地条目

模块 29 **没有 TUI/desktop 组件、命令、面板或路由**。只有零散的 UI 义务与架构约束：

> 「反查接口不存在/不完整。应对：优先使用 provider 的 list/search by external id；没有就 `NeedsManualReconciliation`；在 UI 中给出“可能已发生”的明确提示。」（29 D11 L468）

> 「用户可能误点批准。应对：审批显示 effect 摘要、目标、不可逆标记、证据；默认拒绝；高风险动作要求二次确认。」（29 D12 L512）

> 「断开会让运行中的 Work 失败。应对：先暂停、给出摘要、允许用户导出/接管；不静默杀 Work；用户可选择“只断开这个 Work”或“断开整个 installation”。」（29 D17 L661）

> 「provider revoke 失败。应对：本地立即失效；记录 `revoke_pending` 并重试；提示用户到 provider 控制台手动撤销；不声称已撤销。」（29 D17 L662）

> 「用户不理解影响范围。应对：显示受影响的 Work、订阅、最后使用时间；提供审计导出；高风险操作二次确认。」（29 D17 L663）

> 「`kiana-host`：在 127.0.0.1 上暴露 webhook 入口（可配置端口），默认不公网监听；公网通过用户自选 tunnel/relay；TLS 终止与签名校验解耦；入站请求不进入 TUI 主线程。」（29 接口表 L1141）

> 「R1 … 必须在 UI 明示。」（29 风险表 L1332）

> 「`crates/kiana-connectors/`（不依赖 `kiana-session`、`kiana-coding-agent`、`kiana-tui`，避免把会话/界面拖进核心）」（29 落地 L1183）

另有两处明确把 UI 排除在执行边界之外：

> 「| Work 授权 | `WorkGrant`、`CapabilityGrant`、短时派生凭据、时间盒扩权、Work 结束回收 | Work 隔离必须落到每次外部请求，不能只落在 prompt 或 UI |」（29 责任表 L24 行，第 3 列为理由）

> 「Work 隔离必须在“每一次外部请求”上成立，而不是在 prompt 或 UI 上成立。」（29 理由段 L203）

结论：连接器交互面（安装向导、重新认证提示、授权范围、不可逆效应审批、断开影响范围、订阅状态、健康/限流暂停、审计导出）全部需要 30/31 新设计；29 只给出必须显示的语义。

### 4.5 需要推送给客户端的事件/快照字段

模块 29 没有定义 `connector.*` 事件名、RPC 方法或快照 schema。以下是 29 明确要求投影/显示的字段，30/31 需要补协议：

- `ConnectorStatusProjection`（给 PM）：健康、需重连、暂停到何时、未知事实（接口表 L1127）；客户端可复用同一投影，但需增加安装/订阅/效应明细。
- `AttentionItem`：`reason`、`effect_digest`、`risk`、`expires_at`；审批结果绑 `approval_id`（接口表 L1126）。
- Work context 投影：`needs_reauth`、`paused_until`、`unknown_since`、`last_error_code`；永不投影 token/refresh/授权码（接口表 L1132）。
- 连接器事实：`FactKind::ConnectorAuth/ConnectorSubscription/ConnectorEffect`，带 `observed_at`/`recorded_at`/`source`/`manifest_hash`（接口表 L1133）；验收只有 `Confirmed` 可作通过证据，`Unconfirmed`/`FailedDefinitive` 阻断（L1134）。
- 安装/凭据：installation state、credential state、scopes granted、`display_login`、最后使用；**不传 secret**。
- 授权：`WorkGrant` 的 actions/resource_scope/expires_at/epoch；`CapabilityGrant` 的时间盒、请求/授予 scope、审批 id。
- 效应：`EffectJournalEntry` 的 effect_id、state、effect class、目标、参数摘要（`intent_digest`）、不可逆标记、证据定位、deadline、attempts、`external_id`（若有）、`NeedsManualReconciliation` 原因。
- 订阅：state、`expires_at`、`renew_at`、`last_cursor`、`unknown_since`；`reauthorizationRequired` 影响哪些 Work。
- 健康/限流：`ConnectorHealth`、`RateLimited{retry_at,scope}`、`QuotaExceeded`、`Unavailable`、`pause_until`；UI 应显示「暂停到何时」而不是「失败」。
- 断开：受影响的 Work 列表、订阅、最后使用时间、`revoke_pending`、provider 侧可能仍有效的提示、审计导出入口（D17 L661–663）。
- 审批：`approval_id`、effect_id、`intent_digest`、manifest_hash、风险、默认拒绝、过期时间；参数变化即旧审批失效。
- 安全事件：安装、同意 scope、scope 变化、刷新失败、撤销、断开、异常访问；可审计导出。
- 客户端绝不能收到：refresh token、access token、授权码、`SealedSecret`、完整凭据文件内容。`ConnectorError` 的 Display 也必须脱敏（L1013）。

### 4.6 与其他模块的 UI 矛盾或空白

- **29 与 27 的通知映射缺失**：29 产生 `AttentionItem`（reason/effect_digest/risk/expires_at），但 27 的 `NotificationIntent` 只有 `principal/kind/fact_version/fact_seq`，审批类才带 `approval_id/args_digest/policy_version`（27 字段契约 L1080–1085）；连接器安装/step-up/效应审批可能不属于某个 Work，27 的 `work_uid/run_id` 定位无法表达。谁产生 `NotificationIntent`、用什么 kind、深链指向哪里，未定义。
- **审批绑定三套**：27 审批通知绑 `approval_id/args_digest/policy_version/TTL`；28 merge/split 绑 `request_key + 成员版本 + watermark`；29 不可逆效应绑 `(effect_id, intent_digest, approval_id)`。TUI/桌面如果只做一个审批面板，需要统一「绑定字段 + 失效原因 + 重新审批」的呈现；26–29 没有给。
- **29 与 28 的 Blocked 冲突**：29 D17 L649 把受影响 Work 标为 `Blocked { reason: ConnectorDisconnected }`；28 D6 L222 明确 `blocked` 不入库、是纯函数。UI 需要区分「WorkLifecycle 的 Blocked」与「portfolio 准入谓词的 blocked」，否则会显示两个互相矛盾的阻塞状态。这是跨模块必须澄清的语义冲突，不是 30/31 能自行解决的。
- **安装/重新认证没有宿主**：29 D5 L258 要求系统浏览器或应用内标签、禁止嵌入式 WebView、精确 loopback 回调。TUI 如何启动浏览器/显示 device code、桌面 Tauri 如何注册 loopback 与 App Links，29 没有设计；31 必须避免把 Tauri WebView 当 OAuth 容器。
- **断开命令与产品文案不一致**：29 D17 L661 说用户可以选择「只断开这个 Work」或「断开整个 installation」，但 `disconnect` 签名只有 installation 级（L649），也没有 `WorkGrant` 级的用户断开命令。UI 不能提供「只断开这个 Work」按钮而不先补接口。
- **provider 侧有效性提示无处承载**：29 R1 L1332/L1353 要求 UI 明示「provider 侧可能仍有效直到过期」；27 的 Public 投影白名单没有这个字段，应用内面也没有定义显示位置。30/31 必须为断开结果页/连接器详情页设计该提示。
- **深链无法定位连接器**：27 D7 L428 的链接只到 Work/Run；连接器安装、重新认证、效应对账、订阅修复都没有深链。用户从通知点进来只能到 Work，不能到具体连接器动作。
- **29 没有事件/RPC 协议**：没有 `connector.*` 事件、没有 `connector.status/list/connect/reauth/disconnect/effects` 方法；31 的 sidecar 订阅与 TUI 的 `/connector` 命令都需要新定义。29 只给了类型与投影字段。
- **29 明确 UI 不是边界**：L24/L203 说隔离不能只落在 UI；前台不得把「本地显示已断开」当成 provider 侧已失效，也不得用 UI 状态替代 `GrantEvaluator`。
- **29 的「入站请求不进入 TUI 主线程」**（L1141）是 30/31 的架构约束：TUI 主循环不得处理 webhook；桌面 webhook 入口在 host/sidecar，需处理 NAT/tunnel/TLS（R6 L1337）与 LocalSet/`!Send`+跨进程锁（R8 L1339）。

---

## 5. 跨模块矛盾与空白汇总

以下编号供模块 30/31 逐条决策；`C` 为冲突，`G` 为空白。

### 5.1 冲突（需要 26–29 的 owner 澄清或 30/31 明确取舍）

- **C1 审批对象不统一**：27 `DecisionRequired` 通用通知（`approval_id/args_digest/policy_version/TTL`）；28 merge/split 审批（`request_key + 成员版本 + watermark`）；29 不可逆效应审批（`(effect_id, intent_digest, approval_id)`）与 step-up 审批（`approval_id` + action/resource）。三套绑定字段与失效条件不同，TUI/桌面不能只做一个「批准/拒绝」面板而不定义统一视图模型。
- **C2 `blocked` 语义冲突**：28 D6 L222 说 blocked 不入库、是纯函数；29 D17 L649 说把 Work 标为 `Blocked { reason: ConnectorDisconnected }`。UI 必须区分「Work 生命周期状态」与「portfolio 准入谓词」；否则同一 Work 可能同时显示「blocked」和「不 blocked」。
- **C3 焦点/置顶/预选三套概念**：28 D10 L291 说 pin 不是焦点、焦点由 `/work use`；27 D7 L441 说深链可预选 Work 但不自动切焦点；28 接口表 L776 再次强调 pin 不是焦点。没有模块定义「预选」的 UI 状态、返回栈、以及用户确认「切换」的交互。30/31 需要 tri-state：当前焦点、预选待确认、仅置顶。
- **C4 TUI 同时是渠道与应用内面**：27 D3 L280 把 TUI/OSC 定为 `Accepted` 渠道，D3 L285 又把应用内面板定为可达 `Seen`；TUI 内同一条通知的 `Accepted` 与 `Seen` 边界未定义。30 必须规定 OSC 写入 ≠ `Seen`，只有面板显式动作才写 ack。
- **C5 可见性/存在性泄露**：27 D7 L436 `Forbidden` 不泄露存在性；28 D10 L287 要求悬空组显示「缺失/无权限」；29 的 principal 分区也要求不跨租户暴露。三者方向一致但没有统一策略：UI 可以在 portfolio 显示「无权限」但不能显示标题/计数；需要一条共用规则。
- **C6 「UI 最后」与早期 UI 落点冲突**：26 D9 L404 要求 P0 先引擎、UI 最后；27 阶段 3 已要求 TUI adapter（L1141–1143）；28 P1 已要求 `/work` 命令（L825）。30/31 应采用「协议/事件先行、界面后置」，并明确 26 的 UI 可晚于 27/28 的 TUI 条目。
- **C7 `revoke_pending` 与「已断开」文案**：29 D17 L662 要求不声称已撤销、R1 L1332 要求明示 provider 侧可能仍有效；27 的 Public 投影白名单（D8 L474）没有该字段。外部通知与桌面断连结果页需要统一文案，不能一个说「已断开」一个说「可能仍有效」。
- **C8 通知失败与 Work 状态**：27 D1 L217–218 说通知失败不影响 Work；28/29 的 UI 又需要显示「待审批」「暂停」「Blocked」。UI 必须把「通知未送达」与「审批未决定」「Work 暂停」「连接器断开」分开，不能用一个红色徽标混合。

### 5.2 空白（30/31 必须补设计或明确不做）

- **G1 通知中心/收件箱（inbox）对象模型**：27 有 `ChannelKind::InApp`、`RecipientProjection`、`AckWatermark`，但没有 inbox 列表项、分组、未读计数、批量已读/忽略、端点管理、空状态。30/31 需要从 27 的 record/ack 语义自行设计 UI 模型。
- **G2 ReturnView / 返回栈**：27 深链可打开 Work/Run，但没有「从通知进入后返回原视图」的导航契约；28 的 portfolio 视图、29 的连接器页也没有统一返回栈。30/31 需要定义路由与返回行为。
- **G3 统一审批面板**：三套审批（C1）需要一个统一模型：标题、风险、目标、参数摘要、不可逆标记、证据、绑定版本、过期、失效原因、默认拒绝、二次确认。26–29 都没有给组件级契约。
- **G4 事件/RPC 协议缺口**：26 只有事件名、无 payload/版本；28 只有 `portfolio.event.v1`、无事件类型；29 没有 `connector.*` 事件/RPC；27 的 `notify.*` 事件只有四种、没有 created/superseded。30/31 需要一份跨模块事件目录（名称、版本、字段、排序、replay、`since`）。
- **G5 客户端投影/脱敏 profile**：26 D8 L358、27 D8 L474–475、29 L1013/L1146 都要求不泄密，但没有一份「可展示字段清单」和统一的 `redaction_version`/`projection_digest` 客户端契约。TUI/桌面各自实现容易漏。
- **G6 模型能力标签的展示规范**：`UNVERIFIED`、`Provisional`、`Stale`、`WeakModelDiversity`、`unprofiled`、`ModelFitExhausted` 没有图标/文案/颜色/排序规范；26 D1 L117 又禁止分数/星级。30/31 需要一套非排名的标签体系。
- **G7 连接器交互面**：安装向导（浏览器/device code/loopback）、重新认证、scope 同意、step-up、效应对账、订阅状态、健康/限流暂停、断开影响范围、审计导出、kill switch 均无组件设计；29 只给语义。
- **G8 portfolio 可视化与读模型**：28 有快照/命令，没有桌面列表/图视图/冲突详情/watermark 不完整提示/分组权限提示；也没有 RPC 快照方法。`PortfolioSnippet` 是给 PM 的上下文片段（≤8 项），不是 UI 列表。
- **G9 深链路由覆盖**：27 只有 `w/{work_uid}/r/{run_id}`；没有连接器、portfolio 冲突、模型决策、记忆候选、预算、handoff 的路由。30/31 需要决定扩展路由（版本化）还是只做应用内导航。
- **G10 通知/事件与桌面推送模型**：27 D9 L513 明确 TUI 无推送时拉取；31 的桌面通过 sidecar 订阅（27 D11 L593），但没有重连、补齐、`since`、背压、窗口失焦/恢复策略。LocalSet/`!Send` 下不能用多线程后台推送。
- **G11 任务背景中的用户预期对象未覆盖**：inbox/ReturnView、handoff 包、预算、记忆候选审批、Sub-PM 树、CompileReport 在 26–29 中基本没有出现（预算只在 26 D10、28 D7/D8、29 的接口边界出现）。30/31 不能只依据本契约，必须从 `00-OVERVIEW.md` 与模块 01–25 补齐这些对象。
- **G12 用户可见的「未读会话」/数据不完整**：28 D11 L305 提到新增「未读会话」列表，但没有字段/交互；`incomplete`/`ReadGap` 的展示也没有规范。30/31 需要定义「数据不完整，冲突未知」的状态。
- **G13 端点/设备管理**：27 有 Endpoint 表和注册/禁用/撤销语义，但没有 UI；多设备 ack 收敛需要显示「哪些设备已读/忽略」，27 未给。
- **G14 无障碍/长度/终端能力**：27 给了 TUI 标题 80/正文 240 字节、系统 64/256、邮件/IM 200/2KB；26/28/29 没有长度上限。30 还需要终端宽度、无语义颜色、复制/粘贴、键盘导航等约束；31 需要窗口尺寸/高 DPI/通知权限。26–29 均未覆盖。

---

## 6. 对模块 30/31 的最小契约建议（不作为 26–29 的既有设计）

1. **先冻结协议，再做界面**：为 26/28/29 补事件与快照 schema（版本化、`kiana-json`、replay/`since`），27 补 `notify.created/superseded` 或明确只靠 `notify.status/list`；30/31 共用同一份客户端事件目录。
2. **一个审批面板模型**：统一 `approval_id` + 绑定字段（`args_digest`/`request_key`+版本+watermark/`effect_id`+`intent_digest`）+ 过期 + 失效原因 + 默认拒绝 + 二次确认；按来源模块渲染差异，不按模块分裂成三个面板。
3. **一个 inbox/ReturnView 模型**：通知是提醒，不是 Work 状态；`Seen/Dismissed/Acted` 分开；未读只由 `Seen` 决定；打开深链预选 Work 但不切焦点；用户确认「切换」后才改焦点；后台通知永不改焦点。
4. **一个状态词汇表**：明确区分「通知投递状态」「Work 生命周期状态」「portfolio 准入 blocked」「连接器健康 paused/blocked」「模型 fit degraded/exhausted」「审批 pending/expired/superseded」。同一徽标不得混用两个权威。
5. **凭据永不出现**：客户端只拿 handle/状态/审计摘要；不显示 token、refresh、授权码、完整凭据路径；所有外部投影走白名单 + 二次脱敏 + 长度上限。
6. **TUI 拉取、桌面 sidecar 推送**：TUI 在输入/焦点回归/下一回合拉取；桌面通过 `kiana-host` sidecar 订阅并补齐 `since`；不得假设多线程推送；取消用 `CancellationToken` 传到 UI 动作。
7. **诚实的文案**：TUI「已发出（终端不保证显示）」；外部「已交给邮件服务/已发送」；只有 ack「已读/已处理」；连接器断开「本地已失效，provider 侧可能仍有效直到过期」；portfolio 冲突「建议」而非「已阻止」（`enforce_admission` 默认 false）。
8. **补齐模块 30/31 自己的对象**：inbox/ReturnView、handoff 包、预算、记忆候选审批、Sub-PM 树、CompileReport 需要从总览与 01–25 模块取契约，不能从 26–29 推导。
