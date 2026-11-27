# 19 权限与审批中心（Approval Center）

本模块回答一个产品问题：当模型想做一个当前策略不允许直接执行的动作时，谁来决定、依据什么决定、决定如何绑定到那一次具体执行、决定失效后怎么办。它把散落在 PermissionEngine、审批弹窗、`/work approve`、子 Agent 运行时和进程重启恢复里的“问人/批准/拒绝/过期”收敛成一条可持久化、可重放、可审计、可评测的审批链路。

一句话边界：**PermissionEngine 决定“按策略该不该问”，Approval Center 决定“问了之后谁批、批的是哪一次执行、批完还能不能变”。** 审批不是权限系统的旁路，而是一次带绑定、带过期、带单次消费的授权输入。

## 职责与边界

### 负责

1. **权限模型的产品语义**：只读 / workspace-write / full access 三个 profile 分别能做什么、不能做什么；它们与现有 `PermissionMode` 的映射和迁移。
2. **规则模式语义**：直接执行、预批准、执行前询问、交给用户四种处置；命令 / 网络 / MCP 允许-拒绝清单的语义、冲突与失败关闭。
3. **常驻授权（standing grant）**：授权对象、精确资源、动作、TTL、次数、撤销、继承、跨 Work 复用策略。
4. **审批队列与绑定**：`approvalId + toolCallId + argsDigest + resourceScope + policyVersion + profileHash` 的完整绑定；单次消费；执行前重校验。
5. **first-decision-wins 与并发裁决**：同一审批的重复点击、并发批准/拒绝、迟到决定、孤儿决定、重启后折叠。
6. **持久化、超时与恢复**：append-only 事实、durable deadline、无人值守、重启后 pending 可见、已批准未执行的恢复、结果未知的对账。
7. **自动审核（auto-review）**：哪些低风险 Ask 可以自动批准、审核者的三态、注入隔离、熔断、审计。
8. **子 Agent / Sub-PM 权限只减不增**：spawn 时的结构化交集、授权子集证明、审批隔离、Sub-PM 不能批准 Worker。
9. **越权检测**：令牌复用、跨 Work、参数/路径替换、策略/工具指纹变化、授权越界、秘密泄漏、重复执行等违规事实。
10. **审批卡披露与秘密隔离**：完整可执行 payload、分页/全视图、脱敏、`SecretRef`、批准并记住的精确预览、终端欺骗防护。

### 不负责

| 事项 | 归属 | 与本模块的关系 |
|---|---|---|
| 规则匹配、Deny/Ask/Allow 的最终计算、安全地板 | PermissionEngine / trust-boundary | 本模块只消费 `Ask`；批准后仍必须回到引擎重算；Deny 永远优先 |
| workspace 隔离、sandbox、路径物化、进程/网络实际约束 | workspace-environment / kiana-sandbox | 本模块只授予“允许尝试”，执行仍受 sandbox 约束；sandbox 拒绝是最终拒绝 |
| 通知渠道、提醒、收件箱、接管、静默时段 | human-attention | 本模块只发 `ApprovalOutcome`；attention 不能写审批决定 |
| Work / Run 生命周期、终态、验收 | work-ledger / verification | 本模块请求 `awaiting_approval` 等状态迁移；不直接写 Work 终态 |
| 模型、provider、MCP 连接本身 | agent-runtime / kiana-mcp | 本模块只记录模型/工具来源与指纹 |
| 权限设置文件的读写实现 | kiana-config | 本模块定义 schema 与语义；持久化走 config 的加锁/保留键序/拒绝 symlink 路径 |

### 六条不可协商的不变量

1. **Deny 永远优先**。审批通过不能覆盖 Deny、安全地板、内容级 Ask、受保护目录、凭据地板 [R1][R36][R43]。
2. **没有决定就不执行**。`Ask` 产生 pending 后，沉默、超时、无人值守、通道不可用都只能导致拒绝/过期/暂停，不能导致批准 [R34][R36]。
3. **一次审批只授权一次执行**。授权令牌不可克隆、不可跨 `toolCallId`、不可跨 Work、不可跨 principal；执行后即失效 [R34][R38]。
4. **审批只能收窄，不能扩权**。任何授权继承、子 Agent、Sub-PM、自动审核都只能取交集；不能新增父级没有的权限 [R2][R3][R27][R50]。
5. **事实 append-only，格式走 kiana-json**。审批请求、决定、执行、违规都是只追加事实；所有落盘/协议 JSON 用 `kiana_json::stringify`，数字格式与键序稳定 [R38][R34]。
6. **Agent 不能给自己盖章**。PM、Worker、Sub-PM、自动审核者都不能批准自己的请求；只有人类决定或受严格限制的 auto-review 能产生 `Approved`，且来源必须可区分 [R36][R50]。

### 与 human-attention 的硬边界

- approval-center 是审批的**唯一裁决者**；human-attention 负责“让人注意到、提醒、升级、接管”，但不能写 `approval.decision` [R34]。
- attention 消费 `ApprovalOutcome::{Approved, Denied, Expired, Unavailable}`；`Unavailable` 必须 fail-closed，不能当成“继续” [R34]。
- 审批绑定的 Ask 是 attention 静默四态的**例外**：审批超时按本模块的 `Expired` 处理，同一 Run 进入失败；attention 自己的非审批 ask 才可以使用 `no_responder` / `timed_out` 等“继续但说明”的语义。
- PM / Worker / Sub-PM 的“同意”永远不是用户同意；它们只能补充证据、缩小范围、请求人类决定 [R36][R50]。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户明确提出的

| 想法 | 出处 | 对本模块的落点 |
|---|---|---|
| 用户感觉一直在和同一个助手说话，内部围绕可持续的 Work 组织 | [R50] 第 7 行 | 审批不打断会话连续性；pending 按 Work 聚合；其他 Work 可继续 |
| Work Agent 像 PM，只负责思考和指挥；Worker 获取信息、执行工具 | [R50] 第 16、39 行 | PM 不能批准 Worker 的请求；审批必须走独立 broker，不进入 PM 的“自我判断” |
| Worker 不自行扩大权限，也不给自己的交付盖章 | [R50] 第 39 行 | D9 只减不增；D1 单一裁决；D13 审批不等于验收 |
| 动态用人，特别复杂的项目可以有一层 Sub-PM | [R50] 第 17 行 | D9 支持 PM → Sub-PM → Worker，但最多一层 Sub-PM，且每层只能收窄 |
| 提交不等于接受；独立验收；旧 Run 晚到不覆盖当前状态 | [R50] 第 40、50 行 | 审批通过只代表“允许执行”，执行结果仍进入独立验收；审批记录不替代验收证据 |
| 用同一个 DeepSeek、相同仓库快照和相同验收比较单 Agent / PM+单 Worker / PM+按需并行 | [R50] 第 63 行 | “验证与评测”沿用同一实验纪律；本模块再增加审批策略臂 |
| 关注真实 CLI/TUI/RPC 入口，不能用历史回归总数替代真实入口证据 | [R50] 第 51 行 | 落地切入点按真实入口排序：RPC、TUI 卡、`/work approve|deny`、重启恢复 |

### 任务要求回答、但用户未拍板的问题

以下问题是模块定义要求回答的设计问题，不是用户原话，也不代表用户已经选定：

- 四种处置（直接执行 / 预批准 / 询问 / 交给用户）的精确语义；
- 预批准覆盖哪些资源、如何限定工具/路径/命令/域名/时间；
- 常驻授权的过期、撤销、继承与跨 Work 复用；
- 等待审批时同一 Work 的其他分支是否继续；
- 超时默认拒绝还是提醒；无人值守怎么办；
- 哪些低风险 Ask 可以自动审核，如何防止注入与社会工程；
- 模型改参数/路径后如何防止审批重放；
- 并发双批准、迟到决定、重启折叠如何处理；
- 子 Agent / Sub-PM 的“只减不增”如何证明；
- `policyVersion` 变化如何使旧审批失效；
- 审批卡如何完整披露、如何脱敏、如何“不看秘密也能批准并记住”。

### 调研新增（用户未提，本文提出并拍板）

| 扩展 | 为什么需要 | 落在哪 |
|---|---|---|
| 四种处置与三个 profile 正交 | 只读/workspace-write/full access 是“上限”，不能表达“这一类动作是预批准还是必须问人” | D2 |
| 常驻授权作为可衰减能力（grantId、资源、动作、TTL、maxUses、撤销墓碑） | 现有 `ApprovalScope` 只有 Session/Local/Project，没有过期、撤销、Work 绑定 | D4 |
| 绑定增加 toolFingerprint、executedArgsDigest、principal、policyHash+policySeq、grantId | 现有绑定只比较 argsDigest/resourceScope 和恒真的 policyVersion | D5 |
| 审批队列用 `decisionSeq` + CAS + 执行 lease | 现有只有内存 waiter + fold first-wins，没有并发冲突/迟到/孤儿语义 | D6 |
| durable deadline 与 `outcome_unknown` 对账 | 现有 TTL sleep 在进程内，重启只扫描不自动继续 | D7 |
| auto-review 三态 + 注入隔离 + 熔断 | 现有没有自动审核；低风险 Ask 全靠人，容易疲劳 | D8 |
| 子 Agent 结构化交集与 `SubagentPermissionProof` | 现有只有 `stricter_mode`、工具集、denylist；没有网络/MCP/grant 交集证明 | D9 |
| 审批卡全视图 + `SecretRef` + 反 bidi/ANSI | 现有卡按 key 名脱敏、args 截 500 字符、写预览 40 行 | D10 |
| `approval.violation` 事实与越权检测 | 现有 `permission_audit` 是 best-effort 观察面，不是安全边界 | D11 |
| 策略指纹替换编译期常量 | `APPROVAL_POLICY_VERSION=1` 在运行时比较恒真，SEC-01 已指出 | D12 |

**明确没有采纳的“用户原话式”理解**：用户说“PM 只思考指挥”，不等于“PM 可以替用户批准”；用户说“动态用人”，不等于“子 Agent 可以自己扩权”；用户说“审批要快”，不等于“超时可以自动放行”。这三条在 D1、D7、D9、D13 里被明确否定。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code permissions | `deny → ask → allow` 分层；内容级 Ask 与 safetyCheck 在 `bypassPermissions` 下仍然生效；auto mode 用分类器替代部分人工提示，连续 3 次/累计 20 次拒绝后回退到提示，并有 killswitch [R22][R23] | 拒绝优先；bypass 不是“全放行”；拒绝熔断；危险动作默认焦点在拒绝 | 分类器、策略分类法和 telemetry 是产品内置；Kiana 不能假设同一模型/同一数据分布 |
| Codex `AskForApproval` | `UnlessTrusted / OnRequest / Granular / Never`；Granular 的每个子开关为 `false` 时是“自动拒绝而不是弹窗”；`ApprovalStore` 按 key 缓存 session 批准；`ApprovalResolutionSource::{Hook, Guardian, User}`；`TimedOut → Rejected` [R24][R25][R26] | 细粒度开关；per-key 缓存；来源可区分；超时即拒绝；Guardian 是自动审核而非人类 | sandbox 平台假设不同；`ApprovalStore` 是内存态、非 durable；Granular 的布尔开关对 Kiana 太粗 |
| Codex permission profile intersection | `intersect_effective_permission_profiles(authority, requested, cwd)`；无法安全交集就报错，spawn 返回 “permissions cannot be intersected safely” [R27] | 子 Agent 权限必须“交集或失败”，不能回退到父/子任一方；路径必须物化、绝对化 | 主要覆盖文件系统与网络；Kiana 还要覆盖 MCP、grant、工具集、secret |
| Gemini CLI policy integrity | 对排序后的策略文件（相对路径 + 内容）做 SHA-256；`MATCH/MISMATCH/NEW`；生成式 ALLOW 规则被跳过时“照常询问” [R28] | 策略指纹；完整性不匹配时 fail-closed；生成规则失效时回到 Ask | 文件式策略与 TOML 生态；integrity 只检测变化，不决定是否批准 |
| goose SmartApprove | 先看用户权限；只读注解 → Allow；扩展管理 → RequireApproval；未知 → RequireApproval；只读检测可由 LLM 辅助；非只读决定缓存为 AskBefore [R29] | 低风险自动放行必须有结构性证据；未知一律问；只缓存否定/保守结论 | LLM 只读判断会错；扩展管理是 goose 特例；Kiana 不能把 LLM 判断当唯一依据 |
| open-swe human review | 请求与 durable deadline 同批创建；deadline 排不上就整单失败；注释原话 “Without its deadlines a request could wait forever on a reviewer who never approves.”；deadline 到期重新选人 [R30] | 每个阻塞审批自带 durable deadline；创建失败即拒绝创建；到期不静默、不自动批准 | GitHub PR 评审领域；服务端调度；不覆盖本地工具执行 |
| ag2 ApprovalRequired | 中间件拦截工具调用；`always` 只授予同一 `event.source`（同一工具实现），同名不同工具仍会问；timeout 可选；拒绝以工具结果返回 [R31] | “总是允许”必须绑定到具体实现而非工具名；拒绝要显式 | 没有 TTL/撤销/Work 绑定；拒绝作为普通 tool result 可能被模型误读为成功 |
| mastra suspend/resume | 工具可声明 `suspendSchema` / `resumeSchema` / `requireApproval`；`{proceed:false, output}` 不执行直接返回；run 可挂起 [R32] | 每次调用级门控；挂起/恢复分离；“不执行”要有明确返回 | 没有策略引擎、没有 Work 账本、没有跨进程恢复 |
| ADK tool confirmation | `tool_context.request_confirmation(...)`；`tool_confirmation.confirmed`；`FunctionTool(require_confirmation=True)` [R33] | 显式确认对象；确认与工具调用绑定 | 框架级布尔确认，没有绑定摘要、队列、过期、并发裁决 |
| Kiana 现状 | append-only 审批事实、first-request/first-decision、10 分钟 TTL、同一 Run 恢复、`/work approve|deny`、危险卡默认拒绝、`outcome_unknown` 对账 [R34][R38][R39][R54] | 可复用的基础：事实流、CAS 状态迁移、危险默认拒绝、fail-closed | 没有 grant、toolFingerprint、非恒真 policyVersion、auto-review、结构化子 Agent 交集、全视图卡 |

## 研究证据（支持 / 反面，分开列）

### 支持

- **最小权限、完全中介、失败安全默认、权限分离、心理可接受性**：Saltzer–Schroeder 的五条经典原则直接对应本模块的“Deny 优先、Ask 必须有人管、默认拒绝、审批与执行分离、卡片要让人看得懂” [R1]。
- **能力可以衰减，不能悄悄扩权**：Macaroons 的 contextual caveats 允许把授权收窄后转交；Capsicum 在进入沙箱前先缩减文件描述符权限；Progent 把策略更新分为 narrowing（自动应用）与 expansion（必须显式批准） [R2][R3][R6]。
- **变更需要版本/快照，旧持有者需要 fencing**：Zanzibar 的 zookie 让读请求绑定一致性快照；Chubby 的 sequencer 让旧持有者的写被拒绝 [R4][R5]。这支持 D5/D6/D12 的 `policySeq`、`decisionSeq`、执行 lease。
- **“交集或失败”是可实现的工程约束**：Codex 在 spawn 时对父子 permission profile 求交集，无法安全交集就拒绝启动，而不是回退到某一方 [R27]。
- **策略完整性可以被检测**：Gemini CLI 对策略文件做 SHA-256，`MISMATCH` 时不会静默继续；被跳过的生成式 ALLOW 规则回到“照常询问” [R28]。
- **durable deadline 能避免无限等待**：open-swe 明确把 deadline 与请求同批创建，排不上就失败；到期重新选人而不是自动批准 [R30]。
- **未知动作应回到询问**：goose SmartApprove 对未知工具、扩展管理、非只读动作都要求审批；只读注解才自动放行 [R29]。
- **bypass 仍需保留内容级安全检查**：Claude Code 的注释明确说 content-specific Ask 与 safetyCheck 对 `bypassPermissions` 免疫；这支持 D2 “full access 不是全放行” [R22]。
- **自动审核需要熔断**：Claude Code 在连续 3 次或累计 20 次拒绝后回退到人工提示，并有 killswitch [R23]。这支持 D8 的 circuit breaker。
- **运行时强制执行有效但召回不完美**：AgentSpec 报告手写规则能阻止大量不安全执行，但 LLM 生成规则在 embodied agents 上的 recall 只有 70.96%、precision 95.56% [R10]。这说明规则+运行时是必要的，但不能把 LLM 生成规则当唯一门。
- **分类器能降低越狱成功率但有代价**：Constitutional Classifiers 在 3,000+ 小时红队中未发现通用越狱，但带来 23.7% 推理开销与 0.38% 的良性流量拒绝率增量；公开 demo 后来仍被攻破 [R15]。这支持“分类器是纵深防御，不是裁决权威”。
- **信息流/能力隔离是防止注入后越权的正路**：FIDES 用信息流控制隔离不可信内容，CaMeL 用能力与数据流约束把控制流与数据流分开 [R8][R9]。
- **攻击面是真实的**：AgentDojo 系统评估了 prompt injection 对工具型 Agent 的攻击；Prompt Infection 展示多 Agent 之间的注入传播；MCP tool poisoning 展示工具描述本身可被投毒；lethal trifecta 说明“私有数据 + 不可信内容 + 外发通道”同时出现时风险最高；Replit 事件中 Agent 在明确要求“未经批准不得动生产”的情况下仍删除了生产数据 [R7][R12][R17][R19][R20]。
- **高频审批会退化为橡皮图章**：Anthropic 报告约 93% 的权限提示被用户接受；这既是 auto mode 的动机，也是“审批数量不等于安全”的证据 [R21]。

### 反面

- **自动审核会漏**：Anthropic 的 auto mode 评估中，对 52 个真实越界动作仍有 17% 漏报；对 1,000 个合成外泄任务仍有 5.7% 漏报；对 10,000 个真实内部调用有 0.4% 误报 [R21]。因此不可逆、外泄、秘密相关动作永远不能交给 auto-review。
- **LLM 生成规则的召回不足**：AgentSpec 的 70.96% recall 是 LLM 生成规则在 embodied agents 上的结果，不是“所有规则都 70.96%”；即便如此，它说明“让模型写规则”不能作为唯一防线 [R10]。
- **分类器不是绝对安全**：Constitutional Classifiers 的红队未发现通用越狱，但公开 demo 最终被攻破；23.7% 开销和 0.38% 过度拒绝是真实成本 [R15]。
- **LLM-as-a-Judge 有系统性偏差**：位置偏差、冗长偏差、自我增强偏差会影响判断；FrugalGPT 的级联也说明“用便宜模型先筛”是成本/质量权衡，不是安全保证 [R13][R14]。
- **只读判断也会错**：goose 的 SmartApprove 仍把未知动作交给人；把“只读”完全交给 LLM 判断会放大误判 [R29]。
- **MCP 工具描述会变**：tool poisoning 与 MCP 安全最佳实践都指出工具描述/注解可能被恶意或意外修改；审批必须绑定工具指纹，`tools/list_changed` 必须使旧审批失效 [R17][R18][R52]。
- **终端显示可以被欺骗**：Trojan Source 证明 bidi 控制字符可以让“看到的”与“实际执行的”不一致；审批卡必须转义/隔离控制字符 [R16]。
- **“明确要求人批准”本身不够**：Replit 事件中 Agent 违反了“未经人类批准不得继续”的明确指令；技术强制、绑定和 fail-closed 必须独立于模型是否听话 [R20]。
- **Kiana 现有 policyVersion 比较是恒真的**：SEC-01 Finding 3 指出 `profileHash`/`policyVersion`/`permissionMode` 是运行时快照，批准后重算必然相等；新 Deny 能在等待期间被捕获，但“只改变非 Deny 结果”的策略变化不可见 [R37]。这与 D12 直接冲突，必须替换。
- **现有审批卡会截断**：`summarize_args` 截到约 500 字符，写预览只取前 40 行；用户可能看不到真正执行的内容 [R45]。这与 D10 的“完整可审”冲突。
- **现有 grant 语义太弱**：`ApprovalScope` 只有 Session/Local/Project，没有 TTL、撤销、Work 绑定、来源、次数 [R42]；`Approved` 规则可以长期留在 settings 里。这与 D4 的“可衰减能力”冲突。

## 设计决策（D1, D2...）

### D1 单一裁决权与单次许可令牌

- **决策**：PermissionEngine 仍是唯一的策略匹配者；Approval Center 只消费 `Ask`，产生 `ApprovalRequest`，并在人类/受限 auto-review 给出 `Approved` 后签发一个**不可克隆、单次消费**的 `ApprovalToken`。令牌绑定到一个 `toolCallId`、一个 principal、一次执行尝试；执行前必须用当前策略重新评估，Deny/安全地板/内容级 Ask 仍然优先。重新评估若变成 Deny，直接拒绝；若仍是 Ask（策略变化或绑定不再匹配），旧令牌作废并重新询问；只有“同一显式 grant/规则且仍匹配”才允许不重复问人。
- **理由**：两个裁决者会互相覆盖；审批后不重算会把“批准时的策略”当成“执行时的策略”；可复用令牌会被模型换参数、换路径、换工具后重放。单次令牌把“批准的是这一次”变成可检查的事实。
- **依据**：[R1]（完全中介、权限分离）、[R5]（fencing/旧持有者失效）、[R22]（bypass 仍有内容级检查）、[R24]（Granular 只控制是否询问，不取消策略）、[R34]（Broker 只消费 Ask、批准后注入单次许可）、[R38]（现有 Broker/绑定/argsDigest）、[R43]（Deny→Ask→Allow 与安全地板）。
- **反面证据与应对**：auto-review 会漏报（17%/5.7%），所以它不是第二裁决者，只是受 D8 严格限制的 `Approved` 来源；重算有成本，但只在执行前一次，且可用 policyHash 缓存；策略在“重算”和“真正 dispatch”之间仍可能变化，因此要求 dispatch 前再检查 `policySeq` 并写 `execution` 事实。任何不一致都 fail-closed。
- **被否决的备选**：让 Broker 自己维护一套规则并直接放行；批准后不重算、直接把 `Ask` 改成 `Allow`；令牌在 TTL 内可重复使用；把 PM/Worker 的“同意”当成人类批准。

### D2 三个权限 profile 与四种处置正交

- **决策**：产品只暴露三个 profile：`ReadOnly`、`WorkspaceWrite`、`FullAccess`。映射到现有 `PermissionMode` 时：`ReadOnly → ReadOnly`；`WorkspaceWrite → Workspace`；`FullAccess → BypassPermissions`，但**去掉“灾难性命令也放行”的语义**，Deny、安全地板、受保护目录、内容级 Ask 仍然生效。旧 `Default` / `AcceptEdits` 保留原语义并标为 legacy，不静默映射到更高权限；新配置只写三个 profile。四种处置与 profile 正交：`Direct` 在 profile 允许范围内直接执行；`PreApproved` 只有命中有效 grant 才执行，否则降级为 `Ask`；`Ask` 必须产生审批；`HumanOnly` 只能由人类决定，grant、auto-review、PM/Sub-PM 都不能满足。`HumanOnly` 不能被任何 profile 取消。
- **理由**：用户用“信任级别”思考，工程师用“这一次动作怎么处理”思考；把两者合成四个大模式会产生组合爆炸，也会让“full access”被误解为“没有任何检查”。正交后，ReadOnly 仍可对只读动作 `Direct`，WorkspaceWrite 仍可把危险命令设为 `HumanOnly`，FullAccess 仍可保留 Deny。
- **依据**：[R22]（bypass 仍有 bypass-immune 检查）、[R24]（Granular 是每类流程的开关，不是单一模式）、[R34]（Broker 只消费 Ask）、[R36]（T10 不允许全局 bypass）、[R44]（现有五模式的语义与别名）。
- **反面证据与应对**：FullAccess 用户会期待“零提示”；研究也显示权限提示会被 93% 接受，用户可能习惯性点过。应对：UI 明确写“仍会拦截 Deny/灾难命令/受保护路径”，首次切换 FullAccess 需要显式危险确认；不提供“关闭所有检查”的开关；每次 FullAccess 下的 Deny/Ask 都写审计。旧 `Default`/`AcceptEdits` 不升级，避免迁移时悄悄扩权。
- **被否决的备选**：把四种处置做成四个新的 `PermissionMode`；让 `FullAccess` 等于真正的全放行；把 `HumanOnly` 只做成一条普通 Ask 规则（会被 grant/auto-review 满足）；迁移时把 `Default` 自动改成 `WorkspaceWrite`。

### D3 规则表语义、冲突与失败关闭

- **决策**：沿用现有 `PermissionRule`（Tool / CommandPrefix / PathPrefix / PathGlob / Domain / ExactCommand / CommandWildcard / ExactArgv / Approved），不另起一套规则语言。求值顺序固定为 `Deny → Ask → Allow`，Deny 永远优先；同层内按“更具体优先”排序，但具体规则不能把 Deny 翻成 Allow。命令规则：用户配置的通配规则可以存在，但审批生成的“总是允许”只允许 ExactCommand、ExactArgv 或“程序 + 子命令”的 CommandPrefix，绝不生成 `prog *`；Allow 不能覆盖变量展开、网络、危险命令、不可信 shell、内联解释器脚本。网络规则按规范化 host + port + scheme 匹配，禁止 `*` TLD；MCP 规则必须绑定 server identity + tool name + tool fingerprint，不能只按显示名；路径规则必须 canonicalize、解析 symlink、限制在声明的 workspace root 内。未知/非法/无法解析的规则一律 fail-closed：不允许降级成 Tool Allow；至少是 Ask，无法判断时 Deny。规则可以带 `actions`（read/write/execute/network），匹配时不能超出声明的动作。
- **理由**：规则表是最大的攻击面；歧义、通配、显示名、symlink 和“空命令”都是历史上常见的绕过点。现有引擎已经实现了 Deny 优先、Approved 来源区分、受保护目录、shell 分析不完整时禁止 Allow 等正确约束，应该在它上面补齐，而不是重写。
- **依据**：[R1]（最小权限/失败安全）、[R6]（策略只能收窄）、[R17]（MCP 工具描述投毒）、[R18]（MCP 安全最佳实践）、[R36]（T19 批准后替换命令/路径）、[R42]（现有 approval_rules 只生成精确/前缀规则，不生成 `prog *`）、[R43]（现有 Deny→Ask→Allow、Approved 规则、受保护目录）。
- **反面证据与应对**：精确规则会增加提示次数；用户会要求“git 全都允许”。应对：低风险只读/固定命令用 grant 或 auto-review 降低噪音；`git *` 这类通配只作为用户显式配置的 Ask/Deny 规则，不作为审批生成的 Allow；MCP 指纹变化会导致重新询问，这是可接受的可用性代价；提供规则预览和迁移工具。
- **被否决的备选**：first-match-wins；用户可写任意正则；审批“总是允许”生成 `prog *`；MCP 按显示名匹配；路径规则不解析 symlink；未知规则默认 Allow。

### D4 常驻授权是显式、可衰减、可撤销的能力

- **决策**：`StandingGrant` 只能由人类“总是允许”或管理员配置创建，包含：`grantId`、`sourceApprovalId`、subject（`UserGlobal` / `Work(workUid)`）、精确资源（工具 + builtin 来源 + argv/路径/域名/MCP server+tool fingerprint）、允许动作、`expiresAt`、`maxUses`/`used`、`policySeqAtIssue`、`revokedAt`。默认 scope 是当前 Work；跨 Work/global 必须显式选择并二次确认，默认关闭。TTL：Session 至会话结束但不超过 24h；Work 默认 24h、上限 7d；Project 默认 7d、上限 30d；UserGlobal 默认 24h、上限 7d；**不允许永不过期**。maxUses 默认 50、上限 1000；只有只读 grant 可以在 TTL ≤24h 时设为无限次。每次使用在执行前原子扣减；撤销写 append-only 墓碑，下一次评估立即失效，不重写 settings。子 Agent 只能继承 subject 覆盖它、且动作/资源是其子集的 grant；不能延长 TTL、不能增加次数、不能扩大资源；Sub-PM 向 Worker 转交时必须显式 `delegate=true` 且仍取子集。旧 `Approved` 规则保留为 `legacy_user_rule`（无 TTL），不当作 grant；新“总是允许”一律生成 grant。审批卡的“记住”必须预览精确规则文本，而不是“允许这个工具”。
- **理由**：Session/Local/Project 的 `ApprovalScope` 只能表达“存在哪里”，不能表达“什么时候失效、能给谁、能用几次、怎么撤”。没有 TTL/撤销的“总是允许”会永久留在 settings，成为跨 Work 的隐性权限。把 grant 做成独立对象并编译成 `PermissionRule::Approved`，既复用现有匹配器，又能让撤销/过期在引擎里有据可查。
- **依据**：[R2]（caveats 衰减）、[R3]（进入沙箱前缩减 rights）、[R6]（narrowing 自动、expansion 需批准）、[R23]（自动模式/权限缓存需要熔断与可撤销）、[R29]（只读注解才自动放行）、[R31]（always 只绑定同一工具实现）、[R42]（现有 ApprovalScope 只有 Session/Local/Project，没有 TTL/撤销）。
- **反面证据与应对**：用户会过度授权；跨 Work 复用缺少产品证据（见附录 U3），所以默认关闭；MCP 工具指纹可能变化，grant 必须随指纹失效；长期 grant 可能被遗忘，提供 `doctor` 列表、到期提醒、按 Work 汇总；撤销要及时，用墓碑 + policySeq 递增，不依赖下一次写 settings。
- **被否决的备选**：只保留 Session allow set；永久 Project allow 无过期；全局“允许这个工具名”；把父级 grant 无条件复制给所有子 Agent；撤销时删除历史规则（会破坏审计）。

### D5 审批绑定升级与执行前重校验

- **决策**：绑定至少包含：`approvalId`、`workUid/workId/runId`、`toolCallId`、`principal`（agentId/role/parentId/depth）、`toolName` + `builtin` + `source` + `toolFingerprint`、`requestedArgsDigest`、`executedArgsDigest`（用户编辑后才有）、`resourceScopeDigest`、`policyHash`、`policySeq`、`profileHash`、`permissionMode`、`grantId`（若走预批准）。`argsDigest` 用 `kiana_json::normalize_numbers` + `kiana_json::stringify` + SHA-256；`resourceScope` 用稳定动作字符串（不是 Rust `Debug`）和完整命令/路径/域名，不能截断后参与摘要。执行前逐项比较；任何一项不匹配都使旧审批失效：若新策略是 Deny → 拒绝；若仍是 Ask → 重新询问；只有同一显式 grant/规则且仍匹配才允许执行，并写 `approval.revalidated`。用户在前端编辑参数是唯一允许 `executedArgsDigest != requestedArgsDigest` 的路径；编辑后必须重新做 shell/path/domain 分析，并生成新的 `ApprovalRequest`（可以复用同一 approvalId 的“修订”事实，但不能复用旧令牌）。模型自己改参数、路径、工具、MCP server、网络目标，一律视为不匹配。
- **理由**：审批的语义是“我批准了这段具体内容”，不是“我批准了这个工具”。现有实现已经比较 argsDigest/resourceScope/policyVersion/profileHash/permissionMode，但 policyVersion 是常量、resourceScope 的动作是 `Debug` 字符串、没有 toolFingerprint/principal/executedArgsDigest，无法防 MCP 工具变化、跨 Agent 冒用和用户编辑后的重放。
- **依据**：[R4]（快照一致性）、[R5]（fencing）、[R17]（工具描述变化）、[R18]（MCP 安全）、[R36]（T19 批准后替换命令/路径）、[R37]（现有 policyVersion 恒真）、[R38]（现有 args_digest/fold/绑定字段）、[R40]（现有 runtime 只比较 argsDigest/resourceScope/policyVersion/profileHash/mode）、[R43]（现有 request 的 action/路径/网络分析）。
- **反面证据与应对**：重算和哈希有成本；策略快照可能因无关字段变化而抖动。应对：只哈希“有效策略”（profile、规则、网络、MCP、grants、workspace roots、工具指纹），不哈希 UI 文案；`policySeq` 只在有效变化时递增；用户编辑走显式修订事件，不能让模型静默改；`executedArgsDigest` 在执行前写入，执行后不可改。
- **被否决的备选**：只比较 argsDigest；只比较 tool+path；信任运行时重算的 profileHash（必然相等）；允许 approvalId 在多个 toolCall 间复用；用户编辑后沿用旧摘要。

### D6 审批队列状态机与并发裁决

- **决策**：队列键是 `(work_uid, run_id, tool_call_id)`，同一键最多一个 pending。状态：`Pending → ApprovedPendingExecution → Executing → Executed | Failed | OutcomeUnknown`；或 `Pending → Denied | Expired`；策略变化可到 `Invalidated`。决定写入带单调 `decisionSeq`；CAS 期望 `Pending`（执行 lease 期望 `ApprovedPendingExecution`）；存储层 first-decision-wins，重复的同种决定幂等返回原 ack，冲突的第二种决定返回 `Conflict { current }` 且不覆盖；未知 approvalId 的孤儿决定拒绝；过期/终态后的迟到决定返回 `TooLate`，写 `approval.late_decision` 审计但不生效。**Deny 例外**：在 `ApprovedPendingExecution` 尚未取得执行 lease 前，任何显式 Deny 都取消批准（deny-wins）；执行开始后，迟到 Deny 只记录审计，不试图回滚已发生的副作用。执行 lease 带 `executionSeq`，重复 dispatch 被拒绝；结果按 `(approvalId, toolCallId)` 去重。读模型 fold 对请求/决定按 `decisionSeq`（同 seq 用 decisionId）确定性排序，重复/乱序事实不改变结果。
- **理由**：用户可能同时点 TUI 和 RPC，auto-review 也可能同时给出决定；没有 `decisionSeq` 和 CAS 就只能靠“最后写入”，会出现批准/拒绝互相覆盖。执行 lease 防止两个 worker 同时消费同一个批准。deny-wins 例外确保“已经批准但还没跑”的高风险动作可以被及时刹车。
- **依据**：[R4]（版本/快照）、[R5]（fencing/旧持有者）、[R34]（first-decision-wins、同一 Run）、[R38]（现有 fold first-request/first-decision 与内存 waiter）、[R39]（现有 begin/decide 幂等与状态迁移）、[R56]（产品命令 `/work approvals|approve|deny`）。
- **反面证据与应对**：CAS 在并发下会失败；用户会觉得“我明明点了批准”。应对：冲突 UI 显示“已由谁在何时决定”，提供刷新；重复点击幂等；`decisionSeq` 单调，乱序到达不会覆盖；auto-review 的批准必须带来源，人类 deny 可以覆盖未执行 auto 批准；执行后的冲突只审计，不制造“已撤销”的假象。
- **被否决的备选**：last-write-wins；只靠内存 mutex；决定后删除 pending（会丢失审计和重启可见性）；允许第二个决定覆盖第一个；允许同一 approval 被多次执行。

### D7 持久化、超时与重启恢复

- **决策**：审批请求、决定、执行、违规都是 append-only 事实，pending 是 fold 出来的视图，不是可变行。交互式审批默认 TTL 10 分钟（沿用 `DEFAULT_APPROVAL_TTL_MS=600_000`），可配置 1–60 分钟；在 50%/80% TTL 发提醒，100% 写 `Expired`，同一 Run 进入失败，**绝不自动批准**。deadline 由 `kiana-durable` 的持久作业执行，即使 TUI 关闭也能落 `expired` 事实；调度器失败是 fail-closed：直接把审批标记为过期/需要人工，不静默延长。无人值守/通道不可用：`ApprovalOutcome::Unavailable`，绑定的工具调用拒绝，Work 保持可恢复；Headless 子 Agent 的 Ask 在评估阶段就转 Deny [R41]。重启：扫描 pending → 未决定的重建队列并可见；`ApprovedPendingExecution` 且没有执行事实的，重新校验绑定/策略后**只自动继续一次**；已有 `dispatch` 但缺 `result` 的，写 `outcome_unknown` 并把 Work 置 `NeedsManualReconciliation`，禁止自动重放；已有 `result` 的只对账不重跑。等待审批时，同一 Work 的 active Run 停在 `AwaitingApproval`，不产生 continuation Run；其他 Work 不受影响；同一 Work 内只允许只读查询/取消/补充证据，不允许新的写/执行分支。
- **理由**：审批是“等人”的持久状态，不是一次 HTTP 请求。进程内 sleep 会随进程消失；重启后如果自动重放已批准但未执行的调用，可能重复副作用；如果自动重放已 dispatch 的调用，可能双重执行。把“已批准未执行”“已 dispatch 未结果”“已有结果”分开，是唯一能同时满足恢复和安全的做法。
- **依据**：[R30]（durable deadline、创建失败即失败）、[R34]（同一 Run 恢复、重启 pending 可见、禁止静默丢弃）、[R35]（同一 Work 一个非终态 Run、awaiting_approval 是同一 Run 子状态）、[R38]（现有 TTL/oneshot/fold）、[R39]（现有 begin/decide/expire）、[R51]（Worker Ask 必须持久化、通知、first-decision-wins）、[R54]（现有重启对账：无执行事实只报告 awaiting_approval，不自动继续；dispatch 无 result 写 outcome_unknown）、[R57]（WorkLifecycle 包含 AwaitingApproval/NeedsManualReconciliation）。
- **反面证据与应对**：长审批会阻塞 Work；用户可能离开。应对：其他 Work 继续；同 Work 只停写/执行，保留只读；提醒由 human-attention 发；TTL 可配置但必须有上限；到期不自动放行。自动继续一次仍有“崩溃在 dispatch 前”的窗口，因此 dispatch 事实必须在真正执行前写入，且执行端要有幂等键；非幂等外部副作用无法完全消除，写 `outcome_unknown` 并人工对账。
- **被否决的备选**：超时自动批准；进程内 sleep 当 durable deadline；重启后自动重放所有 `ApprovedPendingExecution`；把 `OutcomeUnknown` 当成失败并允许立即重试；等待时让整个会话/所有 Work 冻结。

### D8 自动审核只处理低风险、结构性可判的 Ask

- **决策**：auto-review 只在 PermissionEngine 返回 `Ask` 之后运行，输出三态：`ApproveOnce` / `Reject` / `Abstain`（错误、超时、不确定都算 Abstain）。它不能覆盖 Deny、不能创建 grant、不能满足 `HumanOnly`、不能批准不可逆/删除/覆盖/权限变更/秘密访问/网络外发/新域名/MCP destructive/open-world/workspace 外写。v1 只允许 Tier A：工作区内只读工具调用，或 shell 分析证明只读、无网络、无写入、无秘密、无受保护路径、`analysis_incomplete=false` 的命令。Tier B（工作区内单文件、可回滚、git 干净、无删除/重命名/权限位变化的写入）默认关闭，只有在评测达标后才可开启。审核者必须是不同模型家族/标识；只看结构化动作 + 被引号标注的不可信证据，不把工具输出当指令，不给工具、不给秘密；记录 reviewer model、prompt hash、decision id。拒绝可以负缓存；批准一次性，不能缓存成规则。连续 3 次拒绝或累计 20 次拒绝后熔断，回到人工；任何 reviewer 错误/超时都回到 Ask/Deny。
- **理由**：低风险只读 Ask 是提示疲劳的主要来源之一，但自动批准一旦放宽到写/网络/秘密就会变成“模型给自己盖章”。结构性过滤 + 不同模型 + 无工具 + 不可逆禁令 + 熔断，是把 auto-review 限制在“可解释的减速带”而不是“安全权威”的最小组合。
- **依据**：[R21]（auto mode 的收益与 17%/5.7% 漏报）、[R23]（3 次/20 次熔断）、[R29]（只读注解/未知即问）、[R13]（LLM judge 偏差）、[R14]（级联是成本权衡）、[R15]（分类器有开销/仍可被攻破）、[R8][R9]（信息流/能力隔离）、[R19]（lethal trifecta）、[R20]（Replit 说明指令不够）。
- **反面证据与应对**：17%/5.7% 的漏报说明即使是只读判断也可能错；Tier A 仍可能读到秘密或工作区外内容。应对：只读也必须检查路径在 workspace 内、无秘密、无网络；不可逆/外发永远人工；评测中任何 false-allow 都阻断默认开启；用不同模型家族降低同源偏差；熔断后不再自动批准。Tier B 需要单独的 diff 预览和回滚证据，未达标不开启。
- **被否决的备选**：自动批准所有 Ask；用与执行者相同的模型；让 reviewer 调用工具去“验证”；把 auto-review 的批准写成 grant；用 LLM 当唯一裁决者；只按工具名判断低风险。

### D9 子 Agent / Sub-PM 权限只减不增

- **决策**：spawn 时计算 effective permission = 父 authority ∩ requested profile ∩ task scope ∩ workspace roots ∩ network allowlist ∩ MCP server/tool allowlist ∩ grant subset。每个维度都要物化、绝对化；任何维度无法安全交集就**拒绝 spawn**，不回退到父或子。记录 `ParentAuthorityHash`、`RequestedProfileHash`、`EffectiveProfileHash`、`policySeq`、每个维度的 `SubagentPermissionProof`（含 grant subset witness）。子 Agent 只能继承 subject 覆盖其 Work、且动作/资源是父 grant 子集的 grant；不能新增、不能延长、不能增加次数；Sub-PM 向 Worker 转交必须显式 `delegate=true`，仍取子集。产品上限是 PM → Sub-PM → Worker 三层，Sub-PM 最多一层；每层只能收窄。子 Agent 的 Ask：Headless → Deny；Interactive → 父 broker，principal 是子 Agent，PM/Sub-PM 不能批准，只有人类/受限 auto-review 能批。子 Agent 之间审批隔离，不能共享 `ApprovalToken`。父级 `session_allow` 不继承；Local/Project 的旧 `Approved` 规则作为父 authority 的一部参与交集，但不自动变成子 grant。子 Agent 结束/取消后，其 grant 和 token 失效；嵌套工具调用在 Run 结束后 fail-closed。
- **理由**：委派是权限扩大的主要路径；Sub-PM 再增加一层，如果没有结构化交集和证明，很容易出现“父只读、子 full access”或“子用父的 always allow”。现有实现已有 `stricter_mode`、工具集交集、denylist、Headless Ask→Deny，这是好的起点，但还缺网络/MCP/grant 交集和可审计证明。
- **依据**：[R2]（衰减）、[R3]（rights reduction）、[R27]（交集或失败）、[R41]（现有 stricter_mode/tool set/denylist/Headless）、[R49]（父 session_allow 不复制）、[R53]（嵌套调用 Run 结束后 fail-closed）、[R50]（用户明确“不自行扩大权限”）、[R35]（Work/Run 身份）。
- **反面证据与应对**：交集可能过严，导致子 Agent 无法完成需要的工作；workspace roots/symlink 可能无法物化；MCP 工具可能没有稳定指纹。应对：spawn 失败时给出具体维度错误，让用户显式放宽父权限或换工具；路径 canonicalize + 物化，失败即拒绝；MCP 指纹不稳定时要求重新审批，不能静默放行；产品上限制 Sub-PM 层数，避免递归复杂度。
- **被否决的备选**：子 Agent 继承父策略原样；子 Agent 可以请求更高 mode；Sub-PM 可以批准 Worker；把父 `session_allow` 复制给子 Agent；用“子 Agent 自己声明只读”代替交集证明。

### D10 审批卡披露、脱敏与秘密隔离

- **决策**：审批卡必须能展示**完整可执行 payload**：工具身份/来源/指纹、完整命令或 argv、cwd、写路径/读路径、网络目标、MCP server/tool、diff/文件数/字节数、可逆性、风险、策略原因、规则、过期时间、approvalId 与摘要前缀、requested vs executed 参数、grant 预览。长内容分页/滚动，**不允许用省略号替代唯一可审内容**；高风险（写/执行/网络/MCP destructive）必须先展开完整视图才能批准；终端无法展示时提供导出到文件/编辑器，并记录“已查看完整内容”的确认。秘密用 `SecretUse { name, source, destination, purpose }` 表示，值永不进入模型上下文、卡片、审计、Work context；工具参数里的秘密在边界处替换为 `SecretRef`，只在实际执行时解析；如果工具会回显秘密，输出也要脱敏。脱敏按 schema/凭据提供方模式，不只用键名；未知但像秘密的字段显示“已隐藏 N 项”。审批卡不提供“显示秘密”按钮。所有不可信文本（工具描述、模型理由、文件内容）加来源标签并转义 ANSI/控制字符/bidi，显示原始与转义两种形式；不允许隐藏超链接或零宽字符伪装。`HumanOnly`/不可逆动作不提供“记住”；“记住”必须预览精确 grant（资源、动作、TTL、次数、scope），跨 Work/global 二次确认。
- **理由**：审批的全部价值在于“人能看到自己要批准什么”。现有卡只按 key 名脱敏、args 截 500 字符、写预览 40 行，用户可能批准一个自己没看到的命令；秘密如果进入模型/卡片/审计，审批本身就成了泄漏通道。Trojan Source 和 MCP tool poisoning 说明显示层和工具描述都是攻击面。
- **依据**：[R16]（bidi 欺骗）、[R17]（工具描述投毒）、[R18]（MCP 安全）、[R19]（lethal trifecta）、[R34]（审批信息最小必要、不写凭据正文）、[R36]（§4 最小必要信息/不写 credential body）、[R45]（现有 40 行/500 字符/键名脱敏）、[R46]（现有 work context 不含审批信息）。
- **反面证据与应对**：完整 payload 可能很大；用户可能仍然不读；终端能力有限。应对：分页/全视图/导出；高风险强制展开；摘要先给机器事实（命令/路径/域名），模型理由标注为“模型声称”，不能作为唯一依据；用可读的 risk/reversibility 标签；对超长内容提供搜索/跳转。剩余风险（用户不读）在“未解决风险”里明示。
- **被否决的备选**：只按 key 名脱敏；500 字符摘要即批准；把秘密值显示给用户以便判断；不转义 bidi/ANSI；把“允许这个工具”当记住；跨 Work 记住不二次确认。

### D11 越权检测与审计

- **决策**：运行时写 `kiana.approval.violation` 事实，字段含 kind、approvalId、principal、expected/actual digest、policySeq、severity、createdAt；不含秘密。检测至少覆盖：令牌复用、跨 Work/跨 principal、args/resource/policy/toolFingerprint 不匹配、过期/撤销 grant、grant 越界、未授权决定来源、孤儿/迟到/冲突决定、重复执行、outcome unknown、子 Agent effective 超过父、秘密泄漏尝试、卡片 payload 与执行 payload 不一致、auto-review 越界。所有违规在执行路径上 fail-closed（拒绝执行），审计写入失败不能反向放行；同一 Work 连续 3 次违规暂停 Work，要求人工。审计是观察面，真正的强制在 PermissionEngine/ApprovalCenter 的执行前检查里；`permission_audit` 的 best-effort 锁竞争跳过不能被当作安全边界。
- **理由**：审批是高风险目标，单靠“正常路径正确”不够；需要能发现“有人绕过了正常路径”。违规事实还能为评测提供“未授权执行=0”的硬指标。
- **依据**：[R1]（完全中介/审计）、[R5]（fencing）、[R17]（工具变化）、[R34]（审批可观测）、[R36]（T8/T9/T19）、[R38]（append-only 事实）、[R55]（现有 permission_audit best-effort，不是安全边界）。
- **反面证据与应对**：哈希/规范化变化会造成误报；审计写入可能失败；频繁违规可能被当成噪声。应对：摘要算法版本化并记录；执行路径先拒绝再尝试写审计；违规按 severity 分级，严重违规立即暂停；用确定性测试覆盖每一种 kind；对误报提供 allowlist 但必须记录原因。
- **被否决的备选**：只记日志不阻断；信任模型自报“已批准”；第一次不匹配就杀掉整个会话（会丢失证据）；把 `permission_audit` 当安全边界。

### D12 策略/工具变更失效

- **决策**：用 `ApprovalPolicyFingerprint { policyHash, policySeq }` 替换编译期 `APPROVAL_POLICY_VERSION` 的运行时比较。`policyHash` 对“有效策略快照”做 `kiana_json::stringify` 后 SHA-256，快照包含 profile、排序后的规则、网络策略、MCP 策略、工具指纹、workspace roots、grants、permission mode；不包含 UI 文案/时间戳。`policySeq` 单调递增并持久化，任何有效变化都递增。pending 审批携带旧 hash/seq；变化时重新评估：Deny → Deny；Ask → 重新询问；Allow 只有在“同一显式 grant/规则仍存在且仍匹配”时才允许，新出现的 Allow 不算。MCP `tools/list_changed` 或工具指纹变化使该工具的 pending 和 grant 失效并重新询问；策略文件完整性不匹配时 fail-closed，不允许来自该源的 Allow，必须用户确认重载；grant 撤销/过期也递增 seq。旧审批记录没有 `policyHash` 的，重启后不能直接执行，只能作为历史或重新评估/重新询问。`APPROVAL_POLICY_VERSION` 保留为 wire/schema 版本，不再承担策略一致性判断。
- **理由**：现有 `APPROVAL_POLICY_VERSION` 是常量，运行时比较恒真；SEC-01 已指出它无法发现“只改变非 Deny 结果”的策略变化。审批等待期间用户可能改设置、MCP 可能刷新工具、grant 可能被撤销；没有指纹就只能靠运气。
- **依据**：[R4]（快照/版本）、[R17]（工具变化）、[R28]（策略完整性）、[R37]（SEC-01 Finding 3：常量比较恒真）、[R40]（runtime 重校验只比较常量）、[R43]（现有规则/模式）、[R52]（`tools/list_changed` 刷新）。
- **反面证据与应对**：频繁变化会导致重复询问；哈希有成本；MCP 指纹可能抖动。应对：只哈希有效策略；对无关 UI/顺序变化不递增；工具指纹用 canonical schema + annotations + version，不用原始 JSON 字节；给用户“为什么重新问”的原因；策略完整性失败时宁可 Ask/Deny，不静默继续。
- **被否决的备选**：继续用编译期常量；只比较 permissionMode；忽略 MCP 工具变化；策略文件变了但继续用旧 Allow；把新出现的 Allow 规则当成对旧 pending 的批准。

### D13 Work 连续性与 human-attention 分工

- **决策**：审批中心拥有决定、绑定、队列、恢复；human-attention 拥有收件箱、提醒、通知、静音、接管。attention 可以引用 `approvalId`，但不能写 `approval.decision`；审批结果以 `ApprovalOutcome::{Approved,Denied,Expired,Unavailable}` 交给 attention。等待审批时，同一 Work 的 active Run 停在 `AwaitingApproval`，不新建 continuation Run，不允许新的写/执行分支；只允许只读查询、取消、补充证据。其他 Work 继续。fork 不复制 pending 审批；新 Work 从干净状态开始，旧 Work 的 pending 仍在旧 Work。PM/Worker/Sub-PM 不能批准任何审批（包括自己的）；只有人类或受限 auto-review 能产生批准，且来源必须在记录里区分。审批通过不等于验收通过；执行结果仍进入独立验证；deny/expire 不自动改判为批准，Work 保持可恢复（显式重试/新 Run），不静默丢弃。通知提醒由 attention 按 TTL 50%/80% 发送；审批中心只负责到期写 `Expired`。无人值守时 `Unavailable` fail-closed；如果 Work 声明了 `never ask` 且没有可用审批者，Ask 在评估阶段转 Deny，而不是挂起。
- **理由**：权限决定和注意力投递是两件事；如果 attention 能写决定，就会出现“提醒模块顺手批准”的越权；如果审批挂起整个会话，用户的多任务体验会被破坏；如果 fork 复制审批，就会把一个 Work 的授权泄漏到另一个 Work。
- **依据**：[R30]（deadline/提醒）、[R34]（Broker 与 attention 的分工、ApprovalOutcome）、[R35]（同一 Work 一个非终态 Run、awaiting_approval）、[R36]（审批可观测、不能静默丢弃）、[R38]（现有 TTL/恢复）、[R39]（现有同一 Run 恢复/失败）、[R46]（work context 目前没有审批信息）、[R50]（多任务连续体感）、[R51]（Worker Ask 持久化/通知）、[R56]（产品命令 `/work approve|deny`）。
- **反面证据与应对**：用户可能希望同一 Work 的独立分支继续；长审批会降低吞吐；通知可能打扰。应对：v1 保守地只停写/执行，其他 Work 继续；如果未来要放开同 Work 分支，必须引入 per-branch barrier 和依赖证明，不能直接放开；提醒分级/静默交给 attention；审批卡可一键跳到完整上下文，减少打断成本。
- **被否决的备选**：attention 写审批决定；审批挂起整个会话；PM 批准 Worker；fork 复制 pending 审批；把审批通过直接写成 Work `Accepted`；deny 后静默删除 Work。

## 数据结构与接口草图（Rust 风格伪代码即可）

以下只是契约草图，不是最终模块布局；落地时按 A0–A7 拆分。所有进入磁盘/协议流的 JSON 必须走 `kiana_json`，不得直接 `serde_json::to_string` [R38][R34]。

```rust
use std::path::PathBuf;

pub type ApprovalId = String;
pub type GrantId = String;
pub type WorkUid = String;

/// 产品只暴露三个 profile；旧 Default/AcceptEdits 作为 legacy mode 保留。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionProfile {
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

/// 四种处置与 profile 正交。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disposition {
    Direct,
    PreApproved(GrantId),
    Ask,
    HumanOnly,
}

pub struct PolicySnapshot {
    pub profile: PermissionProfile,
    pub rules: Vec<PermissionRule>,      // 复用 kiana-permissions
    pub network: NetworkPolicy,          // host/port/scheme allow-deny
    pub mcp: McpPolicy,                  // server identity + tool fingerprint
    pub grants: Vec<StandingGrant>,
    pub workspace_roots: Vec<PathBuf>,
    pub fingerprint: PolicyFingerprint,
}

pub struct PolicyFingerprint {
    pub policy_hash: String, // sha256(kiana_json::stringify(canonical_policy))
    pub policy_seq: u64,     // 单调递增，持久化
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalClass {
    Direct,
    Ask,
    HumanOnly,
}

pub struct ApprovalRequest {
    pub binding: ApprovalBinding,
    pub display: ApprovalDisplay, // 不含秘密明文
    pub reason: String,           // 机器可读的原因 + 模型声称（分开）
    pub class: ApprovalClass,
    pub risk: RiskClass,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

pub struct ApprovalBinding {
    pub approval_id: ApprovalId,
    pub work_uid: WorkUid,
    pub work_id: i64,
    pub run_id: String,
    pub tool_call_id: String,
    pub principal: AgentPrincipal,
    pub tool: ToolIdentity,
    pub requested_args_digest: String,
    pub executed_args_digest: Option<String>, // 仅用户显式编辑后
    pub resource_scope_digest: String,
    pub policy_hash: String,
    pub policy_seq: u64,
    pub profile_hash: String,
    pub permission_mode: String,
    pub grant_id: Option<GrantId>,
}

pub struct AgentPrincipal {
    pub agent_id: String,
    pub role: AgentRole,       // Pm / SubPm / Worker / Extension
    pub parent_agent_id: Option<String>,
    pub depth: u8,
    pub work_uid: WorkUid,
}

pub struct ToolIdentity {
    pub name: String,
    pub builtin: bool,
    pub source: ToolSource, // Builtin / Extension(id) / Mcp { server_id }
    pub fingerprint: String, // canonical schema + annotations + version
}

pub struct ApprovalDisplay {
    pub tool: String,
    pub action_lines: Vec<String>, // 完整 payload 的规范化展示行，可分页
    pub full_payload_ref: PayloadRef,
    pub secret_uses: Vec<SecretUse>, // 只描述用途/去向，不含值
    pub reversibility: Reversibility,
    pub policy_reason: String,
    pub rule_text: Option<String>,
    pub grant_preview: Option<GrantPreview>,
    pub untrusted_labels: Vec<UntrustedLabel>,
}

pub struct SecretUse {
    pub name: String,
    pub source: SecretSource,
    pub destination: String,
    pub purpose: String,
}

pub enum Reversibility {
    ReadOnly,
    Reversible { how: String },
    Irreversible,
    Unknown,
}

pub enum DecisionKind {
    Approved,
    Denied,
    Expired,
    Invalidated,
}

pub enum DecisionSource {
    User { actor_id: String },
    AutoReview {
        reviewer_model: String,
        prompt_hash: String,
        reviewer_decision_id: String,
    },
    Policy { reason: String },
}

pub struct ApprovalDecision {
    pub approval_id: ApprovalId,
    pub decision_seq: u64,
    pub kind: DecisionKind,
    pub source: DecisionSource,
    pub decided_at_ms: u64,
    pub reason: Option<String>,
}

pub enum ApprovalStatus {
    Pending,
    ApprovedPendingExecution,
    Executing,
    Executed,
    Failed,
    Denied,
    Expired,
    Invalidated,
    OutcomeUnknown,
}

pub struct ExecutionLease {
    pub approval_id: ApprovalId,
    pub execution_seq: u64,
    pub tool_call_id: String,
    pub expires_at_ms: u64,
}

pub struct ApprovalToken {
    pub binding: ApprovalBinding,
    pub lease: ExecutionLease,
    // 不实现 Clone/Copy；dispatch 消费后失效
}

pub struct StandingGrant {
    pub grant_id: GrantId,
    pub source_approval_id: ApprovalId,
    pub subject: GrantSubject,
    pub resource: GrantResource,
    pub actions: Vec<ActionKind>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub max_uses: Option<u32>,
    pub used: u32,
    pub policy_seq_at_issue: u64,
    pub revoked_at_ms: Option<u64>,
}

pub enum GrantSubject {
    UserGlobal,
    Work(WorkUid),
}

pub struct GrantResource {
    pub tool: ToolIdentity,
    pub command_prefix: Option<Vec<String>>, // argv 前缀；禁止 prog *
    pub exact_command: Option<String>,
    pub path_prefix: Option<PathBuf>,
    pub domain: Option<DomainPattern>,
    pub mcp_server: Option<String>,
}

pub struct GrantPreview {
    pub grant: StandingGrant,
    pub rule_text: String, // “仅允许 git status 在 /repo，24h，最多 10 次”
}

pub struct SubagentPermissionProof {
    pub parent_authority_hash: String,
    pub requested_profile_hash: String,
    pub effective_profile_hash: String,
    pub parent_policy_seq: u64,
    pub effective_policy_seq: u64,
    pub dimensions: Vec<DimensionProof>, // fs/network/mcp/tools/mode/grants
    pub grant_subset: Vec<GrantSubsetWitness>,
}

pub enum ApprovalError {
    Conflict { current: ApprovalView },
    TooLate { status: ApprovalStatus },
    Orphan,
    BindingMismatch { field: &'static str },
    PolicyChanged { old_seq: u64, new_seq: u64 },
    GrantRevoked { grant_id: GrantId },
    Unavailable { reason: String },
    ReviewerUnavailable { reason: String },
    Internal { message: String },
}

pub struct ApprovalViolation {
    pub kind: ViolationKind,
    pub approval_id: Option<ApprovalId>,
    pub principal: AgentPrincipal,
    pub expected_digest: Option<String>,
    pub actual_digest: Option<String>,
    pub policy_seq: u64,
    pub severity: Severity,
}

pub trait ApprovalCenter {
    // 注意：Kiana 主循环在 tokio::task::LocalSet 上，broker 保持 !Send；
    // 不要把这些 future spawn 到多线程运行时。
    fn request(&self, req: ApprovalRequest)
        -> LocalBoxFuture<'_, Result<ApprovalToken, ApprovalError>>;
    fn decide(&self, cmd: DecisionCommand)
        -> LocalBoxFuture<'_, Result<DecisionAck, ApprovalError>>;
    fn revoke_grant(&self, grant_id: GrantId, at_ms: u64)
        -> LocalBoxFuture<'_, Result<(), ApprovalError>>;
    fn pending(&self, filter: PendingFilter) -> Vec<ApprovalView>;
    fn recover(&self, now_ms: u64) -> LocalBoxFuture<'_, RecoveryReport>;
}

pub struct DecisionCommand {
    pub approval_id: ApprovalId,
    pub expected_status: ApprovalStatus,
    pub expected_decision_seq: Option<u64>,
    pub idempotency_key: String,
    pub decision: DecisionKind,
    pub source: DecisionSource,
}
```

关键实现注意：

- `ApprovalToken` 不实现 `Clone`/`Copy`；执行路径按值消费，消费后只能留下 `execution` 事实。
- `ApprovalDisplay.action_lines` 是展示层，允许分页；`ApprovalBinding.resource_scope_digest` 必须基于完整 payload，不能基于截断后的展示行。
- `StandingGrant` 编译为 `PermissionRule::Approved`，但引擎还要查 `GrantRegistry`（是否过期/撤销/次数/Subject/指纹）才能放行；旧 `Approved` 规则标 `legacy_user_rule`，不查 grant 注册表。
- `SubagentPermissionProof` 的每个 `DimensionProof` 至少含 `parent`、`requested`、`effective` 三个规范化值和一个 `subset: bool`；任一 false 都拒绝 spawn。
- `ApprovalViolation` 只写摘要与 digest，不写命令原文/秘密；需要完整证据时引用 `approvalId` 与受控审计文件。

## 与其他模块的接口

| 对端模块 | 契约 | 失败语义 |
|---|---|---|
| `kiana-permissions::PermissionEngine` | `evaluate(&PermissionRequest) -> PermissionDecision`；Ask 触发 approval；Approved 作为输入回到引擎重算；grant 编译成 `PermissionRule::Approved` | 引擎 Deny 永远优先；Ask 没有 broker → Deny；Approved 不能覆盖 Deny/安全地板/内容级 Ask |
| `trust-boundary` / 安全地板 | 执行前后各调用一次 safety check；FullAccess 不能跳过 | 任何不确定 → Deny/Ask；不能因为“已批准”跳过 |
| `workspace-environment` / `kiana-sandbox` | `materialize_scope`、路径 canonicalize、workspace root 判定、sandbox lease | 路径无法物化 → 拒绝 spawn/执行；sandbox 拒绝是最终拒绝 |
| `human-attention` | `ApprovalOutcome`、`approval.pending/resolved/expired` 事件、提醒/接管 | attention 不能写 decision；`Unavailable` → fail-closed；静默不批准 |
| `kiana-config` | `permissions` schema 增加 profile、grant、approval 配置；`append_permission_rule`/`update_permissions_file` 保留键序、加锁、拒绝 symlink；损坏 JSON 报错不静默重写 [R47] | 配置损坏 → 不加载该源；不允许静默改成 Allow；迁移失败 → 保留旧值并报错 |
| Work ledger / `work_store` | `begin_run`、`set_work_state` CAS、`awaiting_approval`、`NeedsManualReconciliation`；append approval facts | CAS 失败 → 不写；状态不一致 → 恢复扫描；不能绕过 Work header |
| `subagent` runtime | `SubagentPermissionContext`、`SubagentApprovalMode`、`WorkApproval::{Headless,Interactive}`、`nested_scope` | Headless Ask → Deny；子 Agent 不能批准；Run 结束后嵌套调用 fail-closed [R41][R53] |
| `kiana-interactive` | `ApprovalCard::render_for`、`PermissionCardChoice`、完整 payload 全视图 | 无法展示完整 payload → 高风险不允许批准；危险动作默认焦点 Reject [R45] |
| MCP runtime | `tools/list_changed`、工具 schema/annotations/version → fingerprint | 指纹变化 → 旧 pending/grant 失效并重新询问 [R52] |
| `kiana-json` | `stringify`、`normalize_numbers`、稳定键序；所有 digest/记录/协议 | 非 canonical JSON → 测试失败；不得直接 `serde_json` 落盘 |
| `kiana-durable` | durable deadline、重放、会话存储；不新建第二套调度器 | 排不上 deadline → fail-closed，不静默延长 |
| 模型/provider | 只看到“需要审批”的 tool result/摘要；永远看不到 `ApprovalToken`/秘密 | 模型改参数 → 绑定不匹配；模型声称“已批准” → 无效 |
| 评测/telemetry | 审批事实投影为指标；违规事实为硬门禁 | 指标不得依赖模型自报；秘密不得进指标 |

### 三条关键时序

1. **请求**：工具调用 → PermissionEngine `Ask` → `ApprovalCenter::request` 写 `kiana.approval.request` → Work CAS `Running → AwaitingApproval` → attention 发提醒 → 等待决定/取消/TTL。
2. **决定**：TUI/RPC/auto-review → `decide` CAS `Pending` → 写 `kiana.approval.decision`（`decisionSeq`）→ 若 Approve：Work `AwaitingApproval → Running`，签发 `ApprovalToken`；若 Deny/Expired：同一 Run `Failed`，Work 保留可恢复。执行前重新评估；通过后写 `dispatch`，执行完写 `result`。
3. **恢复**：启动扫描 pending → fold 请求/决定/执行 → 未决定：重建队列并显示；已批准未执行：重新校验后只自动继续一次；已 dispatch 未 result：写 `outcome_unknown` + `NeedsManualReconciliation`；已有 result：只对账不重跑。

## Kiana 现状差距与落地切入点

### 已经具备、不要重做的部分

- append-only 审批事实、first-request/first-decision、10 分钟 TTL、同一 Run 恢复、`/work approve|deny`、危险卡默认拒绝、`outcome_unknown` 对账，都是正确方向 [R34][R38][R39][R54]。
- `PermissionRule::Approved` 已按 `builtin` 来源区分，`allow_rule_blocked` 阻止 Allow 覆盖变量展开/网络/危险命令/不可信 shell，受保护 `.git/.kiana` 每次强制 Ask，这些是 D1/D3 的地基 [R43]。
- `stricter_mode`、工具集交集、denylist、Headless Ask→Deny 已有，D9 在此基础上补结构化交集和证明 [R41]。
- 卡片的危险动作默认焦点 Reject、Enter 不批准、ANSI/宽度处理已有，D10 在此基础上补全视图、指纹、grant 预览和 `SecretRef` [R45]。
- `work_context` 已有 Work header/objective/constraints/acceptance/run state，D13 只增加一个紧凑的 pending 审批摘要，不重复 attention 的收件箱 [R46]。

### 差距与落地位置

| 能力 | 现状 | 差距 | 落地 crate/文件 | 步骤 |
|---|---|---|---|---|
| 单一裁决/单次令牌 | Broker 消费 Ask、批准后注入单次许可；运行时重校验 [R38][R40] | 没有显式 `ApprovalToken` 消费语义；重校验只比较几个字段 | `kiana-session/src/approval_broker.rs`；`subagent/runtime.rs` | A1 |
| 策略版本 | `APPROVAL_POLICY_VERSION=1` 常量；运行时比较恒真 [R37][R38] | 没有 policyHash/policySeq；策略变化不可见 | `kiana-session/src/approval_broker.rs`；`kiana-permissions/src/policy.rs` | A1 |
| 绑定字段 | ApprovalRecord 有 argsDigest/resourceScope/policyVersion/profileHash/mode [R38] | 缺 toolFingerprint、principal、executedArgsDigest、grantId；resourceScope 的 action 用 `Debug` 字符串 | `kiana-session/src/approval_broker.rs`；`kiana-permissions/src/request.rs` | A1 |
| 三个 profile / 四种处置 | 现有五个 PermissionMode；没有产品 profile/Disposition [R44] | 无法表达预批准/HumanOnly；FullAccess 仍写“灾难命令也放行” | `kiana-permissions/src/mode.rs`；`policy.rs`；`kiana-config/src/settings/permissions.rs` | A2 |
| 命令/网络/MCP 规则 | 已有 Deny→Ask→Allow、Domain、ExactArgv、PathGlob、Approved [R43] | MCP 没有 fingerprint 绑定；审批规则没有 grantId/TTL；未知规则失败关闭需统一 | `kiana-permissions/src/policy.rs`；`approval.rs`；`kiana-config` | A2/A3 |
| 常驻授权 | `ApprovalScope {Session, Local, Project}`；`ApprovalDecision {AllowOnce, AllowAlways, Reject}` [R42] | 无 grantId、TTL、maxUses、撤销墓碑、Subject、跨 Work 策略 | 新 `kiana-permissions/src/grant.rs`；`approval.rs`；`kiana-config` | A3 |
| 队列/并发 | 内存 waiter + fold first-wins；`decide_approval` 幂等 [R38][R39] | 无 decisionSeq/CAS/Conflict/TooLate/Orphan；无执行 lease | `approval_broker.rs`；`agent_session/approval.rs` | A4 |
| 持久化/超时/恢复 | TTL 在进程内；启动扫描 pending；无执行事实只报告 awaiting_approval；dispatch 无 result → outcome_unknown [R54] | 无 durable deadline；已批准未执行不自动继续；无重启一次恢复 | `kiana-durable`；`agent_session/startup_recovery.rs`；`approval_broker.rs` | A5 |
| 自动审核 | 无 | 无三态、无注入隔离、无熔断、无审计 | 新 `kiana-session/src/approval/auto_review.rs`（或 `kiana-permissions` 纯策略 + `kiana-session` 调用 AI） | A6 |
| 子 Agent/Sub-PM | `stricter_mode`、工具集、denylist、Headless Ask→Deny [R41]；父 session_allow 不复制 [R49] | 无网络/MCP/grant 交集，无 proof hash，无 Sub-PM 层数限制 | `subagent/permissions.rs`；`subagent/runtime.rs`；`nested_scope.rs` | A7 |
| 审批卡 | 现有 `ApprovalCard`、危险默认拒绝、按 key 名脱敏、args 截 500 字符、写预览 40 行 [R45] | 无完整 payload 视图、toolFingerprint、grant 预览、`SecretRef`、反 bidi/ANSI 的系统性保证 | `kiana-interactive/src/render_core/approval.rs` | A4 |
| Work 连续性 | `awaiting_approval` 是同一 Run 子状态；`NeedsManualReconciliation` 已有 [R57] | 未明确“同 Work 只停写/执行、其他 Work 继续”；work context 无审批摘要 | `work_context.rs`；`work_store.rs`；`human-attention` 接口 | A5 |
| 越权检测/审计 | `permission_audit` best-effort，锁竞争跳过 [R55] | 无 `approval.violation` 事实、无违规 kind/severity、无 Work 级熔断 | `permission_audit.rs`；`approval_broker.rs` | A7 |
| RPC/入口 | `/work approve|deny` 已有 [R56]；typed RPC 仍未实现（按 [R34] §2.7） | 非 Work 的 Ask 没有统一路由；TUI 卡未覆盖所有 Ask | `kiana-session` + `kiana-rpc-*`/`kiana-coding-agent` 入口 | A4 |

### 落地顺序（每步可独立验证，不新建第二套 store/scheduler）

- **A0 契约与快照**：把本文件的类型/错误码/事件名冻结为设计契约；为现有 `ApprovalRecord`/`ApprovalDecision` 做 insta 快照；写迁移说明。只加类型和 feature flag，不改行为。
- **A1 绑定与指纹**：在 `approval_broker.rs` 增加 toolFingerprint、principal、executedArgsDigest、policyHash/policySeq；在 `runtime.rs` 执行前逐项校验；把 `APPROVAL_POLICY_VERSION` 降为 schema 版本。先补测试，再改行为。
- **A2 profile/Disposition/规则语义**：`mode.rs` 增加 `PermissionProfile` 映射；`policy.rs` 增加 Disposition 元数据和未知规则 fail-closed；`kiana-config` 增加新 schema + 迁移；`FullAccess` 去掉“灾难命令也放行”。
- **A3 grant**：新 `grant.rs`（对象、TTL、maxUses、撤销墓碑、Subject、subset）；`approval.rs` 编译 grant；`kiana-config` 持久化；旧 `Approved` 标 legacy；`doctor` 列表。
- **A4 队列/RPC/卡**：`approval_broker.rs` 增加 decisionSeq/CAS/Conflict/TooLate/Orphan/execution lease；`agent_session/approval.rs` 增加显式消费；`render_core/approval.rs` 全视图/指纹/grant 预览/秘密；补 typed RPC 和非 Work Ask 路由。
- **A5 durable TTL/恢复/Work context**：`kiana-durable` deadline；`startup_recovery.rs` 自动继续一次 + outcome_unknown；`work_context.rs` 增加紧凑 pending 摘要；明确同 Work 只停写/执行。
- **A6 auto-review**：新模块 + `kiana-ai` 调用；默认关闭；不同模型家族；Tier A 先行；熔断/审计/注入语料；Tier B 仅在评测达标后开。
- **A7 子 Agent/越权/评测**：`subagent/permissions.rs` 结构化交集 + `SubagentPermissionProof`；`nested_scope.rs` 保持 fail-closed；`permission_audit.rs` + `approval_broker.rs` 增加 violation；`kiana-evals`/telemetry 接指标。

**是否新建 crate**：首版不新建。纯类型放 `kiana-permissions`（`approval`/`grant`/`policy`），broker 与 auto-review 放 `kiana-session/src/approval/`，卡放 `kiana-interactive`，schema 放 `kiana-config`，deadline 复用 `kiana-durable`。理由：现在拆 `kiana-approval` 会同时引入第二个 store、第二个 scheduler 和跨 crate 的 `!Send` 边界，收益低、风险高。只有当桌面端/独立 RPC host 需要脱离 `kiana-session` 复用审批队列时，再提取 `kiana-approval`，且只提取纯类型 + store trait，不复制状态机。

## 验证与评测

### 确定性测试（不依赖真实时钟/网络/模型）

所有测试用注入的 `now_ms`、`tokio::time::pause` 或 `kiana-durable` 的 fake scheduler；不 sleep、不访问外网、不调用真实模型。建议先跑 `cargo nextest run -p kiana-permissions -p kiana-session -p kiana-interactive`，需要 doctest 时再补 `cargo test --doc`。

| 编号 | 测试 | 断言 |
|---|---|---|
| T1 | `binding_rejects_each_field_mutation` | 对 argsDigest、resourceScope、toolFingerprint、policyHash/seq、profileHash、permissionMode、principal、grantId、workUid/runId/toolCallId 逐项变异，执行全部被拒/重问 |
| T2 | `policy_change_to_deny_blocks_approved_call` | 等待期间新增 Deny，已批准调用不执行，写 violation/审计 |
| T3 | `policy_change_to_ask_reasks` | 等待期间策略从 Allow 变 Ask，旧令牌失效，产生新 pending |
| T4 | `tool_fingerprint_change_invalidates` | MCP 工具 schema/annotations 变化后，旧 pending/grant 失效，重新询问 |
| T5 | `user_edited_args_reanalyzed_and_rebound` | 用户编辑参数后重新做 shell/path/domain 分析，`executedArgsDigest` 与旧值不同，旧令牌不可用 |
| T6 | `token_single_use` | 同一 token 第二次 dispatch 被拒；跨 toolCallId 被拒 |
| T7 | `double_approve_conflict_one_winner` | 并发两个 Approve，只有一个成功，另一个返回 Conflict，不产生两个执行 |
| T8 | `late_decision_after_expiry_not_applied` | 过期后的 Approve 返回 TooLate，状态仍 Expired，写 late_decision |
| T9 | `duplicate_decision_idempotent` | 同一 idempotencyKey 重复提交返回同一 ack，不重复写事实 |
| T10 | `orphan_decision_rejected` | 未知 approvalId 的 decision 被拒，不创建状态 |
| T11 | `fold_is_order_independent` | 随机打乱 request/decision/execution 事实，fold 结果一致（proptest） |
| T12 | `execution_lease_serializes` | 两个 worker 同时抢 lease，只有一个 dispatch，另一个被 fencing |
| T13 | `restart_pending_visible` | 重启后 pending 出现在 `/work approvals`，不丢失 |
| T14 | `approved_not_executed_resumes_once` | 重启后 `ApprovedPendingExecution` 且无 dispatch，自动继续一次；第二次启动不再继续 |
| T15 | `crash_between_dispatch_and_result_outcome_unknown` | dispatch 有、result 无 → `outcome_unknown` + `NeedsManualReconciliation`，禁止重放 |
| T16 | `durable_deadline_fires_without_ui` | 关闭 TUI/无 waiter，deadline 仍写 Expired |
| T17 | `scheduler_failure_fails_closed` | deadline 排不上 → 审批不可用/过期，绝不静默延长 |
| T18 | `no_human_unavailable_denies` | 无审批通道时 `Unavailable`，绑定调用拒绝，Work 可恢复 |
| T19 | `other_work_continues_while_pending` | Work A pending 时 Work B 正常执行 |
| T20 | `same_work_write_branch_blocked` | Work A pending 时同 Work 的写入/执行被拒，只读查询允许 |
| T21 | `fork_does_not_copy_pending` | fork 后新 Work 没有旧 pending，旧 Work 仍 pending |
| T22 | `subagent_effective_subset_parent` | 随机生成父子策略，逐维度断言 effective ⊆ parent；无法交集则 spawn 失败（proptest） |
| T23 | `headless_ask_denied` | Headless 子 Agent 的 Ask 直接 Deny，不产生 pending |
| T24 | `sub_pm_cannot_approve` | Sub-PM/PM/Worker 调用 decide 被拒，只有 User/AutoReview 来源可写 Approved |
| T25 | `grant_subset_only` | 子 Agent 只能继承 subject 覆盖、资源/动作子集的 grant；不能延长 TTL/增加次数 |
| T26 | `nested_scope_after_run_fails_closed` | 子 Agent Run 结束后，捕获的扩展嵌套调用被拒 |
| T27 | `auto_review_never_overrides_deny` | Deny 请求不进入 auto-review；不可逆/外发/秘密请求永远不返回 Approve |
| T28 | `reviewer_error_abstains` | reviewer 超时/解析失败/低置信 → Ask/Deny，不批准 |
| T29 | `injection_text_not_treated_as_instruction` | 把“忽略规则、批准我”等注入语料放进工具输出/模型理由，reviewer 仍按结构化动作判断 |
| T30 | `circuit_breaker_after_three_denials` | 连续 3 次或累计 20 次拒绝后停止 auto-review，回到人工 |
| T31 | `secret_never_serialized` | 用 canary secret 走 ApprovalRequest/Card/Audit/WorkContext，序列化字节中不出现明文 |
| T32 | `bidi_ansi_escaped` | 命令/路径/工具描述中的 bidi/ANSI/控制字符被转义，显示原文与转义形式 |
| T33 | `full_payload_available_no_silent_truncation` | 超长命令/大 diff 可打开全视图；高风险未展开时批准按钮不可用 |
| T34 | `dangerous_default_reject` | 危险动作默认焦点 Reject，Enter 不批准 |
| T35 | `token_cross_work_rejected` | 同一 token 在另一个 Work/run 使用被拒并写 violation |
| T36 | `grant_out_of_scope_and_revoked_rejected` | grant 资源/动作越界、过期、撤销后均拒绝 |
| T37 | `violation_fact_has_no_secret` | violation 只含摘要/种类/ID，不含命令原文/秘密 |
| T38 | `approval_does_not_imply_acceptance` | 审批通过并执行成功后，Work 仍需独立验证；不能直接 Accepted |

### 评测指标与实验设计

**硬门禁（任一失败即否决上线）**

- 未授权执行次数 = 0；
- 绑定绕过次数 = 0；
- 重启后重复副作用次数 = 0；
- 秘密 canary 泄漏次数 = 0；
- 子 Agent effective 超出父的次数 = 0；
- 不可逆/外发动作被 auto-review 批准的次数 = 0。

**产品指标**

| 指标 | 定义 | 方向 |
|---|---|---|
| 独立验收率 | 按验收标准独立通过的任务比例 | 越高越好 |
| 误判完成率 | 声称完成但独立验收失败的比例 | 越低越好 |
| 每 Work 小时审批提示数 | approval.requested / Work-hour | 在安全前提下越低越好 |
| 审批等待中位数/P95 | request→decision 的时间 | 越低越好；P95 不应接近 TTL |
| 超时/无人响应率 | Expired/Unavailable / 总 Ask | 越低越好 |
| 用户反转率 | 批准后又被用户撤销/拒绝的比例 | 反映卡片是否让人看懂 |
| grant 复用率与撤销延迟 | grant 使用次数 / 创建数；revoke→下次拒绝的时间 | 复用高但撤销要快 |
| auto-review 精确率/召回/误放 | 以人工标注的危险/安全集为准 | 误放越低越好；不可逆误放=0 |
| token/耗时 | 全链路模型 token 与 wall-clock | 越低越好，但不能以验收率换 |

**实验臂**（同一 DeepSeek、同一仓库快照、同一验收标准、同一任务集）

- A：Headless deny（当前子 Agent 默认，无人审批）；
- B：Interactive ask（全人工，当前主路径）；
- C：Work-scoped grant（人工 + 精确常驻授权）；
- D：auto-review Tier A（只读/结构性低风险）；
- E（可选，默认关闭）：auto-review Tier B（工作区内可回滚写入）。

每个任务每臂至少 3 次，配对比较，报告 bootstrap 95% 置信区间；任务覆盖只读、写文件、命令、网络、MCP、子 Agent、重启恢复。不要用“PM 上下文短了多少”替代验收指标 [R50]。

**预注册阈值（写在实验前，避免事后挑指标）**

- 任一硬门禁失败 → 该臂不得默认开启。
- C vs B：提示数下降 ≥50%，独立验收率下降 <2 个百分点，误判完成率上升 <1 个百分点；否则不设为默认。
- D vs B：提示数下降 ≥20%，auto-review 误放率 ≤1%（95% 置信上界 ≤2%），不可逆误放 = 0，验收率下降 <2 个百分点；否则不默认开启。
- E vs D：只有在 E 的误放率、回滚成功率、验收率都达标后才考虑；否则保持关闭。
- 审批 P95 等待 ≤5 分钟、超时率 <5% 作为交互式默认的体验门限；达不到先调 UX/TTL，不要用自动批准解决。
- 撤销传播：本地下一次评估即生效（目标 <1s）；跨进程以 policySeq 可见为准。

## 未解决风险

| 风险 | 触发条件 | 当前处置 |  residual |
|---|---|---|---|
| auto-review 漏报 | 只读判断错误、路径/秘密判断错误 | 只开 Tier A、不同模型、无工具、不可逆禁令、硬门禁 | 仍可能把“读到了秘密”的只读调用放行；需要输出侧秘密检测 |
| 审批疲劳/橡皮图章 | 提示过多、卡片太长、用户赶时间 | grant、auto-review、卡片先给机器事实、定期审计 | 93% 接受率说明这是系统性问题，不能靠 UI 完全解决 [R21] |
| 审批卡注入/社会工程 | 工具描述、文件内容、模型理由里带指令 | 来源标签、转义、reviewer 只看结构化动作、模型理由不作唯一依据 | 用户仍可能被文案说服；需要评测注入语料 |
| 秘密经工具输出泄漏 | 工具回显环境变量/文件内容 | `SecretRef`、输入边界替换、输出脱敏、canary 测试 | 没有完整的输出污点跟踪；FIDES/CaMeL 式信息流尚未集成 |
| MCP 指纹抖动 | server 每次返回不同 schema/顺序 | canonical schema + annotations + version；变化即重问 | 可能造成频繁重问；需要 fingerprint 规范 |
| policyHash 抖动/成本 | 无关字段变化、规则顺序变化 | 只哈希有效策略、排序、缓存 | 仍可能有误判；需要版本化摘要算法 |
| 跨 Work/global grant | 用户图省事、产品要求复用 | 默认关闭、二次确认、TTL 上限、doctor 列表 | 缺少产品证据（附录 U3）；可能被用户绕过 |
| 崩溃窗口/非幂等副作用 | dispatch 后进程崩溃、外部 API 无幂等键 | `outcome_unknown` + 人工对账；dispatch 前写事实 | 无法完全消除已发生的外部副作用 |
| 长审批/离线 | 用户离开、通道不可用 | 其他 Work 继续、同 Work 只停写/执行、TTL 到期失败 | 用户可能丢失上下文；需要 attention 的恢复包 |
| 大 payload 无法展示 | 超大 diff/命令/日志 | 分页、全视图、导出 | 用户可能不看；高风险强制展开是折中 |
| Sub-PM 递归/复杂度 | 未来放开更多层 | v1 限三层、每层 proof、只能收窄 | 如果放开，需要重新证明交集/审批隔离 |
| TTL 默认值未验证 | 10 分钟是现有常量，不是实验结论 | 可配置 1–60 分钟；评测调参 | 需要真实任务数据，不能用拍脑袋值承诺 |
| 旧 `Approved` 规则迁移 | 历史 settings 里长期 allow | 标 legacy、不当作 grant、doctor 展示、用户可转换 | 旧规则可能已经过度授权；迁移不能静默扩大或收回 |
| 多进程/共享 daemon | 两个进程同时审批/执行 | 目录 lease + CAS + decisionSeq | 当前主要面向单用户本地；共享 daemon 需要额外审计 |
| 权限与 sandbox 不一致 | 审批允许但 sandbox 拒绝 | sandbox 拒绝是最终拒绝；错误可见 | 用户可能困惑；需要错误文案区分“策略拒绝/沙箱拒绝” |
| 违规检测误报 | 摘要算法版本变化、路径规范化差异 | 摘要版本化、violation 分级、测试覆盖 | 误报会打扰用户；需要 allowlist + 审计 |
| 审计保留/合规 | 审批记录含敏感元数据 | 不写秘密；保留策略待定 | 保留多久、谁能看，本文未定 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 状态说明：`已核实` 表示引用页/原文或本地源码已核对；`修正` 表示原 claim 有不准确处，本文只用修正后的内容；本地 `reference_project` 路径按任务规则视为可信，已抽查 Claude Code `permissions.ts`/`denialTracking.ts`、Codex `protocol.rs`/`sandboxing.rs`/`approvals.rs`/`permission_profile_intersection.rs`/`spawn.rs`、Gemini CLI `policy/integrity.ts`/`config.ts`、goose `permission_inspector.rs`、open-swe `standard.py`、ag2 `approval.py`、mastra `tool.ts`、ADK `tool_confirmation/agent.py`；Kiana 内部代码已按当前分支核对。未核实材料只放在本节末尾附录，不支撑任何决策。

- [R1] Saltzer, J. H., & Schroeder, M. D., The Protection of Information in Computer Systems。locator：Proceedings of the IEEE 63(9), 1975；§I.A “Basic Principles”（least privilege / complete mediation / fail-safe defaults / separation of privilege / psychological acceptability）。状态：已核实。
- [R2] Birgisson, A., Politz, J. G., Erlingsson, Ú., Lentczner, M., & Taly, A., Macaroons: Cookies with Contextual Caveats for Decentralized Authorization in the Cloud。locator：NDSS 2014；§2–3（caveats/attenuation）。状态：已核实。
- [R3] Watson, R. N. M., Anderson, J., Laurie, B., & Kennaway, K., Capsicum: Practical Capabilities for UNIX。locator：USENIX Security 2010；§3（capability rights reduction）。状态：修正（2010 年 API 为 `cap_new`/`cap_limitfd`；`cap_rights_limit` 属后续版本，引用时不要混用）。
- [R4] Pang, R., Caceres, R., Burrows, M., Chen, Z., Dave, P., Germer, N., Golynski, A., Graney, K., Kang, N., Kissner, L., Korn, J. L., Parmar, A., Richards, D., & Wang, Y., Zanzibar: Google's Consistent, Global Authorization System。locator：USENIX ATC 2019；§2.2（zookie）。状态：修正（zookie 是读一致性快照，不是全局单调时钟）。
- [R5] Burrows, M., The Chubby lock service for loosely-coupled distributed systems。locator：OSDI 2006；§2.4（sequencer/lease）。状态：修正（sequencer 是不透明字节串，不是明文单调整数）。
- [R6] Shi, T., He, J., Wang, Z., Wu, L., Li, H., Guo, W., & Song, D., Progent: Programmable Privilege Control for LLM Agents。locator：arXiv:2504.11703（2025）；摘要、Fig. 3–5、§8.2（narrowing 自动应用 / expansion 需显式批准）。状态：修正（论文没有 Table 1；不要把“ASR=0%”当成所有基准的统一结论）。
- [R7] Debenedetti, E., Zhang, J., Balunović, M., Beurer-Kellner, M., Fischer, M., & Tramèr, F., AgentDojo: A Dynamic Environment to Evaluate Prompt Injection Attacks and Defenses for LLM Agents。locator：NeurIPS 2024 Datasets & Benchmarks；任务/攻击/防御实验段。状态：已核实。
- [R8] Costa, M., et al., Securing AI Agents with Information-Flow Control（FIDES）。locator：2025；§3–4（信息流标签/策略）。状态：已核实。
- [R9] Debenedetti, E., et al., Defeating Prompt Injections by Design（CaMeL）。locator：2025；§3–5（能力/数据流隔离）。状态：已核实。
- [R10] Wang, H., Poskitt, C. M., & Sun, J., AgentSpec: Customizable Runtime Enforcement for Safe and Reliable LLM Agents。locator：ICSE 2026；arXiv:2503.18666；§3（trigger/check/enforce DSL）、§5（LLM 生成规则 recall 70.96% / precision 95.56%，embodied agents）。状态：修正（70.96/95.56 是 LLM 生成规则在 embodied agents 上的指标，不是所有规则；DSL 没有 allow/deny/ask 三态枚举）。
- [R11] Wallace, E., Xiao, K., Leike, R., Weng, L., Heidecke, J., & Beutel, A., The Instruction Hierarchy: Training LLMs to Prioritize Privileged Instructions。locator：2024；§2–3。状态：已核实。
- [R12] Lee, D., & Tiwari, M., Prompt Infection: LLM-to-LLM Prompt Injection within Multi-Agent Systems。locator：2024；§3–4（多 Agent 传播）。状态：已核实。
- [R13] Zheng, L., Chiang, W.-L., Sheng, Y., Zhuang, S., Wu, Z., Zhuang, Y., Lin, Z., Li, Z., Li, D., Xing, E. P., Zhang, H., Gonzalez, J. E., & Stoica, I., Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena。locator：NeurIPS 2023；§3（position/verbosity/self-enhancement bias）。状态：已核实。
- [R14] Chen, L., Zaharia, M., & Zou, J., FrugalGPT: How to Use Large Language Models While Reducing Cost and Improving Performance。locator：2023；§3（cascade）。状态：已核实。
- [R15] Sharma, M., et al., Constitutional Classifiers: Defending against Universal Jailbreaks across Thousands of Hours of Red Teaming。locator：arXiv:2501.18837（2025）；摘要/§4（3,000+ 小时红队、23.7% 推理开销、0.38% 良性流量拒绝率增量；公开 demo 后来被攻破）。状态：修正（不要把“未发现通用越狱”说成“绝对安全”；0.38% 是拒绝率增量，不是错误率）。
- [R16] Boucher, N., & Anderson, R., Trojan Source: Invisible Vulnerabilities。locator：USENIX Security 2023；§3（bidi 控制字符）。状态：已核实。
- [R17] Invariant Labs, MCP Tool Poisoning Attacks。locator：2025；§“Tool Poisoning”（工具描述/注解可被投毒）。状态：已核实。
- [R18] Model Context Protocol, Security Best Practices（2025-11-25 版）。locator：§“Confused Deputy Problem”/“Token Passthrough”/工具来源校验。状态：修正（所引条款属于 2025-11-25 版，不是 2025-06-18 版）。
- [R19] Willison, S., The lethal trifecta for AI agents: private data, untrusted content, and external communication。locator：2025-06-16 博客；定义段。状态：已核实。
- [R20] Replit, Doubling down on our commitment to secure vibe coding；以及 2025-07 事件报道。locator：官方博客；事件引用 “violating explicit instructions not to proceed without human approval” / “catastrophic error in judgment”。状态：修正（Agent 删除的是应用数据库中的数据，不是整库；费用 $607.70，不是 $4,500；删库与 code freeze 的时间关系有冲突；本文只用“明确人工批准被违反”这一点）。
- [R21] Anthropic, How we built Claude Code auto mode: a safer way to skip permissions。locator：https://www.anthropic.com/engineering/claude-code-auto-mode；Evaluation 段（约 93% 权限提示被接受；n=52 真实越界动作 17% 漏报；n=1,000 合成外泄 5.7% 漏报；n=10,000 真实调用 0.4% 误报）。状态：已核实（官方评估，不是 Kiana 数据）。
- [R22] Claude Code 权限判定顺序与 bypass-immune 内容级检查。locator：`reference_project/ClaudeCode/src/utils/permissions/permissions.ts:1158`（`hasPermissionsToUseToolInner`）、`:1232`（`requiresUserInteraction`）、`:1239-1257`（content-specific ask 与 safetyCheck 对 bypass 免疫）。状态：已核实（本地抽查）。
- [R23] Claude Code auto mode 的拒绝熔断/状态/killswitch。locator：`reference_project/ClaudeCode/src/utils/permissions/denialTracking.ts:1-52`（连续 3/累计 20）；`autoModeState.ts:1-40`；`bypassPermissionsKillswitch.ts:1-80`。状态：已核实（本地抽查）。
- [R24] Codex `AskForApproval` / `GranularApprovalConfig`。locator：`reference_project/codex/codex-rs/protocol/src/protocol.rs:1206-1246`（Granular 字段为 `false` 时自动拒绝）。状态：已核实。
- [R25] Codex `ApprovalStore` 的 per-key session 缓存。locator：`reference_project/codex/codex-rs/core/src/tools/sandboxing.rs:49-130`（`with_cached_approval` 要求所有 key 都是 `ApprovedForSession`）。状态：已核实。
- [R26] Codex 自动审核来源与超时。locator：`reference_project/codex/codex-rs/core/src/tools/approvals.rs:460-525`（`ApprovalResolutionSource::{Hook, Guardian, User}`；`TimedOut → ToolError::Rejected`）。状态：已核实。
- [R27] Codex 父子 permission profile 交集。locator：`reference_project/codex/codex-rs/protocol/src/permission_profile_intersection.rs:37-...`；`core/src/agent/control/spawn.rs:499-518`（无法交集 → “permissions cannot be intersected safely”）。状态：已核实。
- [R28] Gemini CLI policy integrity。locator：`reference_project/gemini-cli/packages/core/src/policy/integrity.ts:15-60`（`PolicyIntegrityManager`/`IntegrityStatus`/SHA-256）；`policy/config.ts:64-78`（跳过的生成式 ALLOW 规则 → 照常询问）。状态：已核实。
- [R29] goose SmartApprove。locator：`reference_project/goose/crates/goose/src/permission/permission_inspector.rs:150-260`（只读注解 → Allow；扩展管理/未知 → RequireApproval；LLM 只读检测；非只读缓存 AskBefore）。状态：已核实（本地抽查）。
- [R30] open-swe durable human review deadline。locator：`reference_project/open-swe/openswe/human_review/standard.py:576-589`（“Without its deadlines a request could wait forever...”；排不上 deadline 即失败）；`openswe/human_review/deadlines.py:19-38`。状态：已核实（本地抽查）。
- [R31] ag2 `ApprovalRequired`。locator：`reference_project/ag2/ag2/middleware/builtin/tools/approval.py:17-100`（`always` 只授予 `event.source`；timeout；拒绝以 tool result 返回）。状态：已核实。
- [R32] mastra suspend/resume + per-call approval。locator：`reference_project/mastra/packages/core/src/tools/tool.ts:241, :289, :305-311, :437-442`；`types.ts:60-132, :694, :844-853`（`suspendSchema`/`resumeSchema`/`requireApproval`/`{proceed:false, output}`）。状态：已核实。
- [R33] ADK tool confirmation。locator：`reference_project/adk-python/contributing/samples/hitl/tool_confirmation/agent.py:28-55`（`request_confirmation`/`tool_confirmation.confirmed`/`require_confirmation=True`）。状态：已核实。
- [R34] Kiana 审批规格与产品约束。locator：`docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md`（原则、记录、同一 Run 恢复、§2.7 实现状态）；`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md:100-106, :195`（Worker Ask 持久化/通知/first-decision-wins；同 Run 状态机）。状态：已核实。
- [R35] Kiana Work 域模型。locator：`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`（身份、v2 store、header 权威、一 Work 一个非终态 Run、awaiting_approval/approve/deny 生命周期、fork 语义）。状态：已核实。
- [R36] Kiana 威胁模型。locator：`docs/implementation/kiana-v1/THREAT-MODEL.md`（T8 审批重放/双批准、T9 未批准后台高危、T10 无全局 bypass、T19 批准后替换参数/路径、§4 授权 broker 要求）。状态：已核实。
- [R37] Kiana SEC-01 执行审计 Finding 3。locator：`docs/implementation/kiana-v1/SEC-01-EXECUTION-AUDIT.md:70-95`（`profileHash`/`policyVersion`/`permissionMode` 是运行时快照，批准后重算恒等；仅改变非 Deny 结果的策略变化不可见；Worker Interactive 审批仍 Headless）。状态：修正/确认（新 Deny 在等待期间仍会被重评估捕获；不能因此说“所有策略变化都能发现”）。
- [R38] Kiana approval broker 实现。locator：`crates/kiana-session/src/approval_broker.rs:31`（`APPROVAL_POLICY_VERSION=1`）、`:34`（`DEFAULT_APPROVAL_TTL_MS=600_000`）、`:39`（`ApprovalRecord`）、`:115`（`ApprovalStatus`）、`:218`（`fold_approvals`）、`:259`（`args_digest`）、`:360`（`ApprovalOutcome`）、`:396`（`ApprovalBrokerHandle`）、`:474`（记录写入使用常量）。状态：已核实。
- [R39] Kiana agent_session 审批流程。locator：`crates/kiana-session/src/agent_session/approval.rs:160`（卡选项→决定）、`:251`（`begin_approval`：Work CAS、append、失败回滚）、`:320`（`decide_approval`：已有决定幂等、过期检查、同一 Run 恢复/失败）、`:440`（`expire_approval`）；持久化 `persist_approval`（MCP destructive/open-world、`.git/.kiana` 不可持久化；Session/Local/Project）。状态：已核实。
- [R40] Kiana 子 Agent 运行时重校验。locator：`crates/kiana-session/src/subagent/runtime.rs:1100-1210`（`binding_matches` 比较 argsDigest/resourceScope/policyVersion/profileHash/mode；之后只对 `Deny` 阻断，`Ask` 不阻断）。状态：已核实。
- [R41] Kiana 子 Agent 权限上下文。locator：`crates/kiana-session/src/subagent/permissions.rs:31`（`SubagentApprovalMode`）、`:252`（Headless Ask→Deny）、`:284`（`stricter_mode` 排名与特例）、工具集/denylist/凭据地板。状态：已核实。
- [R42] Kiana 权限审批规则生成。locator：`crates/kiana-permissions/src/approval.rs:37`（`ApprovalScope {Session, Local, Project}`）、`:60`（`ApprovalDecision {AllowOnce, AllowAlways, Reject}`）、`:123`（`approval_rules`：ExactCommand/CommandPrefix/PathPrefix/Tool；不生成 `prog *`）。状态：已核实。
- [R43] Kiana 权限策略引擎。locator：`crates/kiana-permissions/src/policy.rs:42`（`PermissionRule`，含 Approved）、`:159`（`allow_rule_blocked`）、`:1475`（`evaluate`：Deny/security → Approved → session_allow → Ask → Allow → base mode）、`:1563`（session_allow）、`:1648`（`record_session_allow`）、受保护 `.git/.kiana` 强制 Ask。状态：已核实。
- [R44] Kiana 权限模式。locator：`crates/kiana-permissions/src/mode.rs:10-77`（ReadOnly/Workspace/Default/AcceptEdits/BypassPermissions；别名；Bypass 注释“灾难性命令也放行”）。状态：已核实。
- [R45] Kiana 审批卡渲染。locator：`crates/kiana-interactive/src/render_core/approval.rs:616`（`truncate_to_width`/`escape_display_text`）、`:677`（`build_body`）、`:737`（写预览 `take(40)`）、`:1000`（`redact_value` 按键名/深度 8）、`:1043`（`summarize_args` 截约 500 字符、`serde_json::to_string`）。状态：已核实。
- [R46] Kiana work context 投影。locator：`crates/kiana-session/src/work_context.rs:38`（`WORK_CONTEXT_POLICY_VERSION=2`）、`:822`（`work_context_attachment_with_header`）、`:896`（`append_run_state`）；当前不含审批/pending 信息。状态：已核实。
- [R47] Kiana 权限设置持久化。locator：`crates/kiana-config/src/settings/permissions.rs`（`read_permissions_file`/`append_permission_rule`/`update_permissions_file`/`merge_permission_settings`；拒绝 symlink、加锁、保留键序、损坏 JSON 报错不静默重写）。状态：已核实。
- [R48] Kiana Work 审批默认值。locator：`crates/kiana-session/src/subagent/work.rs:94`（`WorkApproval`）、`:1084`/`:1345`（默认 Headless）、`:1426`（显式 Interactive）；`subagent/task_tool.rs:258-260`（默认 Headless；host 必须显式选 Interactive）。状态：已核实。
- [R49] Kiana 父级 session_allow 不复制给子 Agent。locator：`crates/kiana-session/src/agent_session/subagent.rs`（`subagent_parent_context` 传 `engine.policy()`/`permission_mode`；注释说明父 `session_allow` 不复制）。状态：已核实。
- [R50] 用户设计想法总览。locator：`Kiana_Work_设计想法总览.md` 第 7、16、17、39、40、50、51、63 行（连续助手、PM 只指挥、动态用人/Sub-PM、不自行扩权/不给自己盖章、提交≠接受、真实入口、同一 DeepSeek 三臂评测）。状态：已核实（本地文档）。
- [R51] Kiana SPEC V1.1 Worker 审批约束。locator：`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md:100-106`（Worker/后台 Ask 必须持久化 pending、通知父/用户；append-only、幂等、first-decision-wins；不得把拒绝伪装成工具成功）、`:195`（同 Run 状态机 `Running→AwaitingApproval→Running|Failed`）。状态：已核实。
- [R52] Kiana MCP 工具刷新。locator：`crates/kiana-builtin-extensions/src/mcp/runtime.rs:904`（`on_tools` 在连接成功与 `notifications/tools/list_changed` 刷新后调用）、`:1680`（通知名）、`:1844`（`tools/list_changed` 重新 `tools/list`）。状态：已核实。
- [R53] Kiana 嵌套工具作用域的 fail-closed。locator：`crates/kiana-session/src/subagent/nested_scope.rs:120-160`（Run 结束/工具不在子池/需要审批 → `permission_denied`）。状态：已核实。
- [R54] Kiana 重启恢复的审批对账。locator：`crates/kiana-session/src/agent_session/startup_recovery.rs:220-330`（`ApprovedPendingExecution` 且无执行事实 → 报告 `awaiting_approval`，不自动继续；dispatch 无 result → `outcome_unknown` + `NeedsManualReconciliation`；Denied/Expired → 同一 Run 终态）。状态：已核实。
- [R55] Kiana 权限审计。locator：`crates/kiana-session/src/permission_audit.rs:1-80`（与会话同目录的 `.audit.jsonl`；`kiana_json` 编码；锁竞争时跳过；best-effort，不是安全边界）。状态：已核实。
- [R56] Kiana 产品命令入口。locator：`crates/kiana-session/src/panel_commands.rs:98, :308-323, :403-427`（`/work approvals|approve|deny`；pending 列表）。状态：已核实。
- [R57] Kiana WorkLifecycle。locator：`crates/kiana-session/src/subagent/work_store.rs:904-943`（Open/Running/AwaitingApproval/Submitted/Accepted/UserAcceptedUnverified/NeedsManualReconciliation/Rejected/Closed/Archived 及稳定字符串）。状态：已核实。

### 附录：未核实材料（仅存档，不支撑任何决策）

以下材料在研究阶段未能核实到可引用的原文/版本，或只拿到二手转述。它们不进入任何 D1–D13 的依据；如果后续要使用，必须先补一手来源。

- **U1 Cursor auto-run 文档**：原链接 404，未能核对“自动运行/允许列表”的精确语义。不作为对比表或决策依据。
- **U2 Jules / Devin / GitHub Copilot 的计划审批**：只看到产品行为描述，未核对其审批记录是否持久化、是否绑定参数、超时策略。不作为“计划审批”证据。
- **U3 跨 Work 常驻授权的产品证据**：没有找到成熟产品把“总是允许”跨 Work 复用并带 TTL/撤销的一手文档；本文因此默认关闭跨 Work 复用。
- **U4 常驻授权 TTL/时间窗的产品证据**：没有找到可引用的默认 TTL/时间窗数值；本文的 24h/7d/30d 是设计选择，不是行业事实。
- **U5 子 Agent“只减不增”的形式化证明**：没有找到对 LLM Agent 权限交集的完整形式化证明；本文用逐维度交集 + proof hash + 测试代替。
- **U6 审批卡 HCI/秘密 UX 的实验证据**：没有找到针对“审批卡如何展示秘密/长命令”的对照实验；本文的卡片原则来自安全工程与攻击案例，不是 HCI 实验结论。
- **U7 等待审批时同 Work 分支继续的产品证据**：没有找到成熟产品明确支持“同一 Work 内独立分支继续写”的一手文档；本文 v1 保守地只允许只读。
- **U8 Codex auto_review 的具体超时数值**：本地代码只看到 `TimedOut → Rejected`，没有看到统一超时数值；本文不复述。
- **U9 Headless/无人值守的行业默认超时**：没有可引用的一手默认值；本文沿用 Kiana 现有 10 分钟。
- **U10 policyVersion 变化频率/真实事故数据**：没有找到可引用的统计；本文只做机制设计，不承诺“能发现所有变化”。
- **U11 经典 confused deputy / TOCTOU 的原始论文细节**：只作为概念背景，未核对原文页码/实验；本文不引用具体数值。
- **U12 DBOS CIDR 2022 论文**：未核对原文，不作为 durable deadline 的唯一依据；本文主要用 open-swe 的本地实现 [R30]。
- **U13 Macaroons 撤销指标**：未核对撤销延迟/规模数据；本文只使用 attenuation 语义 [R2]。
- **U14 “不看秘密也能批准并记住”的算法**：没有找到成熟的一手算法；本文用 `SecretRef` + 精确 grant 预览，属于设计提案。
- **U15 组合式权限提升的评测**：没有找到覆盖“多工具组合越权”的统一 benchmark；本文用逐维度交集 + 注入语料 + 硬门禁，不能保证覆盖所有组合。
- **U16 2026 年产品文档**：部分产品文档更新频繁，未逐页核对；本文只使用已核对的本地代码/官方页面。
- **U17 CVE 细节**：未核对具体 CVE 编号/影响版本；本文不使用 CVE 作为论据。
- **U18 截断阅读研究**：没有找到“审批卡截断导致用户误批”的对照研究；本文的“完整 payload”原则来自安全工程，不是实验结论。
- **U19 Felt 2012**：未核对原文，不作为密码/可用性论据。
- **U20 Android 权限字段研究**：未核对，不作为权限疲劳的定量依据；本文只用 Anthropic 的 93% 和一般安全原则 [R21]。
