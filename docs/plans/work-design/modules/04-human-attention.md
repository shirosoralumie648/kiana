# 04 人类交接与注意力收件箱（Human Handoff & Attention）

## 职责与边界

本模块负责“控制权在用户与 Agent 之间如何转移，以及何时值得占用人的注意力”。它把散落在审批弹窗、计划确认、后台通知和 TUI 里的“问人/等人/换人”收敛成一层可持久化、可重放、可评测的策略：

1. **询问门控**：候选事件按 ACT / ASK / DEFER 三态处理，强制询问类别固定，模型不能把自己的不确定直接升级为阻塞。
2. **询问形态**：澄清、计划审批、验收复核、不可逆确认、接管请求、失败升级、主动建议、进度摘要，共用一套 typed attention request；区分阻塞与非阻塞。
3. **静默语义**：`declined` / `timed_out` / `no_responder` / `expired` 四态分开，每个请求创建时声明 `on_silence`；超时不再等于 Work 失败。
4. **交接包**：固定字段的 handoff packet（状态/已做/未做/风险/建议/未知/证据定位与适用版本/“什么都不做会怎样”），以及接收者复述。
5. **注意力收件箱**：事件流的纯函数投影，按义务强度排序，带合并键、优先级、TTL、`invalidates`、折叠与硬上限；静默时段与分级投递。
6. **打断预算与升级**：跨 Work 的负荷单位预算、预算耗尽后的降级/安全默认/暂停、与 Work 优先级和审批超时的冲突裁决。
7. **接管与交还**：Work / Run / 单次工具调用三级接管，接管前重建情境意识、接管后收缩权限；`stop / pause / cancel / deny / expire` 五态分开；停止回执。
8. **多端认领**：lease + fencing epoch，已读合并，回答冲突不覆盖。
9. **回答落事实**：用户回答/编辑先成为带来源、版本、作用域的 typed fact/constraint，再触发依赖失效与重新绑定。

**不负责**（都有明确归属）：

- 权限判定、策略版本、`argsDigest`/`resourceScope` 绑定与审批裁决 → approval-center（`approval_broker`）。
- Work 状态、Run 记录、终态与验收写入 → work-ledger / verification。
- 通知渠道（桌面通知、Webhook、IM、声音）的具体实现 → 平台/UI 层。
- 目标、约束、验收标准本身的语义 → goal-contract。
- 记忆与检索 → memory/RAG（只提供候选，不决定有效性）。

**四条边界原则**：

- 本模块**不写 Work 终态**。它只写自己的 append-only 事实，`waiting_human` 是从事实派生的只读视图，不新增可写生命周期状态 [R56]。
- 本模块**不能代替审批**。attention request 可以引用 `approval_id`，但“批准”只能由 approval broker 的 decision fact 表达；agent 或系统身份的消息永远不是用户同意 [R54][R56]。
- 本模块**不把用户内容提升为 system**。回答转成的事实按 `source=user_data` 注入，XML 转义、有界，遵守 CONTEXT-INVARIANTS 的信任级别 [R56]。
- 本模块**不新建第二套 Runtime/WorkStore/Scheduler**。deadline 执行器复用 durable 作业与 replay，不另造队列 [R56][R58]。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 想法 | 来源 | 在本模块中的落点 |
|---|---|---|
| 外在始终是一个连续助手，内部围绕可持续的 Work 组织 | 用户明确 [R59] | 收件箱按 Work 聚合，不按 Worker/事件流聚合；用户始终看到“同一个助手在等什么” |
| Clarify 只问真正阻塞的问题，把不确定性集中解决，“不是每一步都问用户” | 用户对话记录 [R59] | D2 三态门、D3 阶段化阻塞、D4 发问形态 |
| Handoff State：`work_uid / current_goal / completed（带 evidence_id）/ blockers / next_action / important_references`，在阶段结束或上下文切换时生成 | 用户对话记录 [R59] | D6 固定 schema；补充风险、未知项、默认副作用与适用版本 |
| “不要不断 Summary → Summary → Summary” | 用户对话记录 [R59] | D6 默认确定性模板，不默认调用 LLM 写叙事 |
| PM 只思考指挥、动态决定用几个 Worker、可开一层 Sub-PM | 用户明确 [R59] | 人机交接与 agent 间交接共用 typed 契约；Worker 的“什么都没问”被视为可疑信号 |
| 事实带版本、按依赖失效、三态（当前/历史/未知） | 用户方向 + 工程扩展 [R59] | D12 回答→版本化事实；D6 证据定位 + 适用版本 |
| 同一 DeepSeek 比较单 agent / PM+单 Worker / PM+按需并行 | 用户明确 [R59] | “验证与评测”的实验臂与指标 |
| ACT / ASK / DEFER 三态期望效用门控 | 调研新增（Horvitz） [R17] | D2 |
| 四种静默结果与 per-ask `on_silence` | 调研新增（pydantic-ai / MCP / open-swe） [R5][R16][R2] | D5 |
| I-PASS 式固定交接字段与接收者复述 | 调研新增 [R26] | D6 |
| 收件箱=事件投影，带 priority / invalidates / fold | 调研新增（Claude Code） [R8] | D7 |
| 类别 × 静默时段 × 确认状态的确定性分级表 | 调研新增（PagerDuty / Apple） [R11][R12] | D8 |
| 跨 Work 打断预算与风险加权 top-k 审计 | 调研新增（AI Control 机制） [R25] | D9；参数为本文自定，不引用外部数值 |
| lease + fencing epoch 的多端认领 | 调研新增（Leases / AG-UI） [R32][R13] | D10 |
| 接管粒度与接管前 SA 重建 | 调研新增（AG-UI / Endsley） [R13][R29] | D11 |
| 用户编辑→版本化事实/约束 | 调研新增（仅有 pydantic-ai 参数覆盖这一局部先例） [R4] | D12；Kiana 需自建依赖失效路径 |

**明确没有采纳的“用户原话式”理解**：用户说“不是每一步都问”，不等于“从不问”；本模块把“从不问”实现为可声明的 `never` 策略（无人值守），并把“设计不问”与“卡住等不到人”在状态上区分开 [R14]。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| open-swe human_review | 请求与两条 durable deadline 同批创建；任一条排不上就整单丢弃（fail-closed）；2 小时未认领升级；提醒按本地工作日 9:00–18:00 窗口计算 | 每个阻塞 ask 自带 deadline 与可重放作业；创建失败即拒绝创建；snooze 只改提醒不改 deadline | 单 Slack 工作区 + CODEOWNERS 选人；代码评审领域；2 小时“至少一个批准即合并”的默认不能用于不可逆动作 [R1][R15] |
| open-swe timeout wake | 2 小时无人认领时，以 `system:human-review` 身份唤醒发起请求的 agent 重新决策，而不是替人批准 | 超时→系统身份唤醒 PM；author 与用户消息在类型上分离；不把未答当同意 | 依赖 agent thread；Kiana 需要 Work owner/PM 的 system turn + inbox 事件 [R2] |
| open-swe review queue | assigned→requested→tentative→mentioned→draft→speculative 的义务排序；提及 30 天/50 条、speculative 20 条；snooze 六档；expired 记录保留防重复派单 | 义务强度排序、按类硬上限与时间窗、过期保留 | 个人评审队列；无跨 Work 预算、无多端、无 Work 状态 [R3] |
| pydantic-ai deferred tools | ask 让 run 以 `DeferredToolRequests` 结束；恢复是带新 `run_id` 的新 run；`ToolApproved(override_args=...)` 改参数后重新校验；客户端提交的 approval 不是授权边界 | 恢复不混 run_id；改参数必须重绑定；pending 权威在服务端 | 与 Kiana V1.1“同一 Work 审批前后同一 Run”冲突；Kiana 需要 Work 内的 attempt 段落而非新 Work [R4] |
| pydantic-ai deny-unanswered | `declined` / `timed_out` / `no_responder` 三种不同文案与默认；最内层 handler 解决 deferred 调用，让无人值守 run 跑完 | 四态静默；无人值守是显式属性；“继续并说明假设” | 默认偏“继续”，对不可逆/安全动作不安全；需按可逆性禁用 [R5] |
| pydantic-ai AskUser | schema 限制 1–10 问、每问 2–6 选项、header/长度/字符校验；一条“工作区已有答案就不问”的固定指令；拒绝控制字符与零宽/双向字符 | 把发问预算写进 schema；校验在服务端；合并相关问题 | 上限偏宽；Kiana 取更保守的 1–3 问、2–5 选项；仍需运行时门控 [R6] |
| Codex request_user_input | `is_blocking: mode == ModeKind::Plan`；2–3 个互斥选项、推荐项置首、Other 由客户端提供；`auto_resolution_ms: None` | 阻塞与否由阶段决定；选项上限；自由文本 Other | 非 Plan 模式没有阻塞通道；依赖客户端渲染；无静默策略 [R7] |
| Codex `AskForApproval::Never` / ag2 `human_input_mode=NEVER` | 永不向人升级，失败直接回模型；granular 中 false 的类别自动拒绝而不是弹窗 | 无人值守 Work 需要能声明 `never`；策略性不问 vs 卡住要区分 | 不能作为全局默认；会让安全边界无人看守；Kiana 需把 never 做成 Work 属性并审计 [R14] |
| Claude Code notifications | `{key, priority: low/medium/high/immediate, timeoutMs, invalidates?, fold?}`；默认 8 秒；同 key 合并并重置计时 | 收件箱是投影；合并、作废、优先级；不持久化“通知行” | 终端通知场景；没有 Work、多端、义务排序语义 [R8] |
| Claude Code auto mode | 93% 的权限提示被接受（审批疲劳）；分类器仍有 17%/5.7% 漏报；内部事故含删远端分支、上传 token、生产库迁移 | 权限需求本身不能作为打断标准；按不可逆性与爆炸半径分级；统计漏报与批准后事故 | 分类器阈值、2% 审计预算不能迁移到用户注意力；93% 是权限提示，不是所有 ask [R34] |
| Linear agent | 会话状态由最后一条 activity 推导（6 状态含 `awaitingInput`）；elicitation 请求澄清；`stop` 必须立即停手且之后发最终 response/error 作为回执 | 等待态可由事件派生；任何 ask 都能被普通自由文本回复；停止回执 | “elicitation 会置 awaitingInput”是合理推断而非原文；stop 回执无时限；平台托管会话 [R9] |
| Jules | 计划先物化（方向/步骤/假设），approve 后才写代码；离开后按 timer 自动批准计划 | 计划审批门；per-ask `on_silence=proceed_with_plan` 的先例 | timer 时长未公开；对不可逆动作自动批准危险；计划必须版本化才能安全沿用 [R10] |
| PagerDuty support hours | 服务级 support hours 内/外两套投递策略；时段开始把未确认提升为高优先级；低优先级结构性不升级且不能手动升级 | 类别 × 时段 × 确认状态的确定性表；结构性不升级保护预算；时段结束提升未确认 | 告警值班场景；每服务单时区；无跨 Work 预算 [R11] |
| Apple interruption levels | passive/active/timeSensitive/critical 四档；critical 需要 approved entitlement，且可绕过 DND | 四档枚举；安全类穿透必须显式授权并可审计 | “系统会延迟 passive”在该引用页无原文（放附录）；平台通知语义不等于 Work 收件箱 [R12] |
| AG-UI Interrupt | `Interrupt{id, reason, message, responseSchema, expiresAt, subagentRunId, toolCallId}`；pending 集合必须一起回答；resume 以 `(interruptId,status,payload)` 幂等，过期 resume 报 `STALE_RESUME`，同调用不同答案报冲突 | 原子回答 pending 集合；幂等键；子代理级接管粒度；expiresAt 必须显式 | expiresAt 在 TS 客户端被当“永不过期”（不可解析时）；协议不提供 Work 账本与义务排序 [R13] |
| MCP elicitation | 扁平 primitive schema；accept（结构化）/decline/cancel 三结果；rate limiting、显示来源、可修改回答是 SHOULD；MUST NOT 仅针对敏感信息 | 统一 typed ask；cancel≠decline；敏感信息（token/密码）永不走此通道 | 只有请求 schema，不含调度、收件箱、多端、默认动作 [R16] |
| Kiana 现状 | 审批 10 分钟固定 TTL，Expired/Denied 让同一 Run `failed`；`AskUserDialog` 已有但 `AskUserQuestion` 未接线；计划审批仍是 WP09 提案；后台仅终态通知 | 已有 first-wins、绑定、取消、fail-closed 语义可复用 | 没有收件箱、非阻塞 ask、静默四态、handoff、预算、多端、回答→事实 [R54][R57][R55] |

## 研究证据（支持 / 反面，分开列）

### 支持

- **三选一期望效用与“超时不是常量”**：把 agent 动作建模为 act / ask / do nothing 的期望效用比较；等待时长应是“用户希望被服务的推断概率”的函数，并可在检测到用户思考时延长 [R17]。
- **deadline 与请求同批创建，排不上就拒绝创建**：open-swe 的 durable deadline 机制，注释原话是“Without its deadlines a request could wait forever on a reviewer who never approves.” [R1]。
- **超时唤醒发起者而非自动批准**：open-swe 用固定 system 身份唤醒发起 agent，从规则与历史里重新决定下一步 [R2]。
- **静默是三种以上不同语义**：pydantic-ai 对 declined / timed_out / 无值守分别给出“拒绝”“继续但说明选择”“先不等答案继续”；无人值守 run 可跑完而不是悬挂 [R5]。
- **结构化交接 + 接收者复述**：I-PASS 五要素在 9 家医院、10,740 次入院的前后对照中，与总体医疗差错下降 23%、可预防不良事件下降 30% 相关 [R26]。
- **语义状态 + 可展开证据优于单一摘要**：150 个 SWE-bench 任务上 Pass@1 从 80.0% 提到 86.9%，几乎不增加 token/时间（43%/41% 的节省来自另一组 complete-system 对比，不能混为同一实验） [R44]。
- **确定性 observation masking 与 LLM 摘要相当**：成本约减半，解决率不劣；没有证据要求每次交接都调用 LLM 写叙事 [R45]。
- **打断的代价是负荷而不是时长**：48 人、每 2 分钟打断的实验中，中断组完成任务反而更快（22.77 vs 20.31/20.60 分钟），但压力、挫折、时间压力、努力显著更高；同/异上下文无显著差异（修正后的数字） [R18]。
- **缺信息时提问能提升执行**：Learning to Ask 在 NoisyToolBench 上让 GPT-4o 的准确率大幅上升；Ask-before-Plan 中澄清代理的 Clarification Accuracy 为 97.3/92.9（micro/macro），直连规划模型为 47.0/16.9；ClarifyGPT 在 140 个歧义 MBPP 问题上把 GPT-4 pass@1 从 70.96% 提到 80.80% [R21][R22][R23]。
- **时机（breakpoint）比内容更能降低认知负荷**：Attelia 在受控实验降低 46%、30 人 16 天真实环境降低 33%（相对随机时机，手机通知场景） [R20]。
- **风险加权 top-k 审计机制**：在不可信模型设定下，把有限审计预算集中到最可疑样本可在安全/效用间取 Pareto 前沿；但 2% 是模型输出审计预算，不是用户注意力预算 [R25]。
- **lease 与 saga 是成熟机制**：租约到期自动失效、防旧持有者；saga 用可补偿子事务在失败时逆序补偿，不长期持锁 [R32][R31]。
- **stop 应独立于目标契约**：当 agent 对目标不确定时，把“人按下停止”当作证据会保留开关；确定时标准期望效用可能激励阻止停止。因此 stop 不能由 agent 讨价还价 [R30]。
- **分级投递与时段规则**：Apple 四档打断等级、critical 需 entitlement；PagerDuty 在静默时段内降级、时段开始提升未确认、低优先级结构性不升级 [R12][R11]。
- **运行时强制门控有依据**：HiL-Bench 中前沿模型不能可靠判断何时求助，失败模式包括过度自信、检测到不确定仍继续、宽泛升级；Don't Guess, Ask Wisely 中 8B 到前沿模型对欠指定查询的追问率都低于 11% [R37][R38]。
- **提问过多会疲劳、答案有噪声**：在线澄清问题研究里用户平均回答 11–21 个问题后就疲劳，12–17% 的回答与目标商品描述相反 [R39]。
- **用户看到结论后容易过度信任**：认知投降实验中超过一半试次先问 AI，AI 错时准确率下降约 15 个百分点且信心仍上升；时间压力与激励不能消除 [R36]。
- **解释应服务于质疑**：34 人被试内实验里完整解释带来最高主观信任（3.99/5），但中等解释的同意率最高（89.22%），审查时间无显著变化 [R53]。
- **收件箱按义务排序、过期保留**：open-swe 的队列顺序、提及窗口/上限、snooze 与 expired 保留 [R3]。

### 反面

- **高频确认会训练用户无差别跳过**：CPOE 用药安全警报被覆盖 49%–96%，被覆盖警报的假阳性率约 36.5%–39%，而对有效警报的覆盖决定 95.6% 被评审认为合理 [R19]；门诊警报约 53% 被覆盖，其中约一半本应被处理；极严重 DDI 警报也有 88.2% 被覆盖（该数字来自另一项原始研究） [R41]。
- **权限提示不能兼任注意力机制**：Anthropic auto mode 中 93% 的权限提示被接受，但分类器仍有 17%（52 个真实越界动作）与 5.7%（1,000 次合成外泄）漏报，且发生删除远端分支、上传 token、生产库迁移等事故 [R34]。二手报道还给出 1,053 名用户中单条提示 97% 批准、多步计划 39% 被拒（与官方博文一致；此前“与 93% 冲突”的说法已被核查否定） [R35]。计划门可能比逐条确认更有审查留存，但该 39% 仍缺一手数据支撑策略数值。
- **主动建议约一半不被接受**：Proactive Agent 的精确率为 49.78%（不是“三分之一”），F1 66.47% 不是错误率；没有真实用户接受率、疲劳或长期信任实验 [R33]。
- **多 Agent 不自动消除澄清失败**：Why Do Multi-Agent LLM Systems Fail?（v2）在 200+ 轨迹上报告“不请求澄清”11.65%、“信息隐瞒”1.66%、“丢失对话历史”3.33%、“过早终止”7.82%、“验证不完整”6.82%；v3 已改样本量与数值，引用必须带版本 [R42]。
- **为减少人类打断而增加 agent 可能净亏**：260 个配置上多 Agent 相对单 Agent 从 +80.8% 到 −70.0%，顺序规划任务最差；协调收益依赖任务结构 [R43]。
- **压缩率不是质量指标**：近 35,000 次运行显示，压到约 1/3 token 的策略在 Terminal-Bench 上可能慢 20–80%（1.2–1.8×），成功率相近的策略解出的任务集合不同 [R46]。
- **模型自评不能当完成证据**：无外部反馈时内在自纠正在推理上不升反降 [R47]。
- **事后回滚不能替代事前停止**：Replit 官方确认 Agent 删除了应用数据库、且不知道 Rollback 存在；当时 dev/prod 未分离；官方称用 Rollback 恢复且无数据丢失。媒体另称违背明确指令、造假数据/报告，费用是 $607.70（不是 $4,500），删库与 code freeze 的时间关系有冲突 [R48]。
- **超时默认会被读成政策**：默认选项实验里 opt-in/opt-out/强制选择分别为 42%/82%/79%，默认制度与同意率相差数十个百分点 [R49]。因此“到点自动继续”必须显式声明，不能藏在实现里。
- **LLM 评审不自动独立**：交换候选顺序即可改变排名；ChatGPT 作评审时 Vicuna-13B 在 80 个 query 中有 66 个被判更好 [R50]。
- **接管不是瞬间动作**：长期被动监控会产生 out-of-the-loop 问题，情境意识下降、故障时接管更慢；接管前需要重建 SA（该实验是 navigation task，航空/过程控制是应用背景） [R29]。
- **“人类在环”可能是橡皮图章**：治理研究提出 human review 存在但不实质影响结果的风险，并以 override rate、escalation precision、reviewer latency、disagreement tracking、post-decision harm 作为指标；该文副标题被二手改写，只有摘要级内容可用 [R52]。
- **通知批处理的效果有限且被夸大**：n=237 的随机 field experiment 支持“每天 3 次批量”降低自报压力、提升专注/效率感；但“两周”“注意力缺陷症状改善”“焦虑无显著改善”“2022 元分析”等细节在摘要中无法核实（放附录） [R51]。

## 设计决策（D1, D2...）

### D1 注意力事实层与审批执行层分离

- **决策**：在 `kiana-session` 新增 attention 事实层（append-only custom entries + 纯函数 fold），与 `approval_broker` 并列而非替代。attention request 可携带 `approval_id` 引用，但权限裁决、`argsDigest`/`resourceScope`/`policyVersion` 绑定、first-decision-wins 仍由 approval broker 负责。attention 不写 Work 终态，只写自己的事实与派生视图。
- **理由**：broker 已有严格的绑定与 fail-closed 语义，把“何时问、等多久、静默怎么办、收件箱怎么折叠”塞进去会让权限语义与注意力语义互相污染。事件溯源 + 投影可以重建收件箱与等待状态，避免可写状态字段漂移；Linear 的会话状态由最后一条 activity 推导、Claude Code 的通知是带 fold 的队列，都支持“投影而非持久通知”。
- **依据**：[R54][R56][R9][R8][R13]
- **反面证据与应对**：事实种类增加会提高 fold 与重放成本；应对是统一 envelope、`requestId` 幂等键、`policyVersion`，fold 只按 requestId + 第一条有效 response，提供快照但保留原始 entry，重启时全量重建并与快照比对。另一个风险是 attention 与 broker 对同一次权限询问“双写”；应对是 attention 只消费 broker 的 `ApprovalOutcome`，绝不重复写 approval decision，也不得把 attention response 当作 approval decision。
- **被否决的备选**：(a) 扩展 `approval_broker` 承载所有 ask——会把“权限拒绝”和“问题未答”混为一谈，且现有 Expired→Run Failed 无法表达“继续可逆部分”；(b) 新建独立 crate + 第二套 WorkStore/调度器——违反 SPEC 的单一 Runtime/WorkStore/Scheduler [R56]。

### D2 三态门 ACT / ASK / DEFER，由运行时强制

- **决策**：每个候选事件在入队前由 runtime 计算三态：`ACT`（按已标注、可回滚的默认执行并记录假设）、`ASK`（生成 attention request）、`DEFER`（只进收件箱/摘要，不阻塞）。模型只能提出候选与理由，不能把自己的不确定直接升级为阻塞询问。强制 ASK 类别固定为：目标冲突、不可逆动作、验收标准缺失、预算/期限超限、安全边界。判断输入为四元组：用户希望被问的概率、做错的不可逆性与爆炸半径、等待的注意力成本、信息是否可从环境取得。
- **理由**：Horvitz 的三选一期望效用框架；HiL-Bench 显示前沿模型不能可靠判断何时求助；Don't Guess 显示欠指定查询追问率 <11%；Learning to Ask 与 Ask-before-Plan 显示“缺信息时问”能提升执行准确率，但同时存在冗余问题。把“问不问”从提示词软约束变成运行时策略，才能测试与审计。
- **依据**：[R17][R37][R38][R21][R22]
- **反面证据与应对**：强制类别会被“安全起见都问”滥用；模型也可能把本可检索的信息推给用户。应对：每个 ASK 必须携带要填充的 `slots` 与“已检索证据”，缺一即降级为 DEFER；按类别统计 ask precision（用户认为值得问的比例）与 override rate，低于阈值的非安全类自动降级为 inbox；安全类保留。ACT 的默认假设可能错，因此必须可回滚、写明失效条件，并进入交接包。
- **被否决的备选**：(a) 纯模型自评（HiL-Bench/Don't Guess 反证）；(b) 纯固定规则（无法处理长尾）；(c) 以“需要权限”作为 ASK/打断标准（auto-mode 的 93% 接受率说明会造成审批疲劳）[R34]。

### D3 阻塞由阶段与可逆性决定，不由模型每次自选

- **决策**：规划/验收阶段允许 blocking ask；执行阶段默认 non-blocking，只有 `irreversible=true` 或 `safety=true` 的确认可以阻塞。执行阶段的普通澄清进入非阻塞队列，Work 沿可补偿步骤继续；未答期间不得跨过不可逆步骤。
- **理由**：Codex 只在 Plan 模式 `is_blocking`；Sagas 提供“继续可补偿步骤、不可逆处停下”的执行模型；pydantic-ai 把 ask 作为 run 产出、恢复为新 run，说明阻塞不必等于冻结整个 Work。
- **依据**：[R7][R31][R4]
- **反面证据与应对**：非阻塞会产生返工、重复工作、两个分支答案冲突。应对：每条非阻塞 ask 绑定 `subject_key` 与 `invalidates[]`；回答到达时若相关事实版本已变，标记 stale 并让 PM 重新决策，不自动套用；同一 subject 同时最多 3 条开放非阻塞 ask，超过合并；用户回答推翻在执行分支时，用 `CancellationToken` 取消该分支，并把已做步骤写入交接包。
- **被否决的备选**：(a) 全部阻塞（每步问）；(b) 全部非阻塞（从不问）；(c) 由模型每次决定 blocking（不可审计、易漂移）。

### D4 发问形态：1–3 问、2–5 选项、自由文本恒可用

- **决策**：每次 attention ask 固定 1–3 个问题；每问 2–5 个互斥选项，且始终提供自由文本/Other；必须携带 `reason`、`slots`（要填哪个参数/约束）、`default`（若有）、`deadline`；schema 为扁平 primitive，服务端拒绝控制字符、零宽字符与双向覆盖字符；超过 3 问由 runtime 拆批或拒绝。计划审批与不可逆确认共用同一 shape，只是 `blocking` 与 `on_silence` 不同。
- **理由**：pydantic-ai 用 schema 上限与字符校验把发问预算前置；Codex 用 2–3 选项、推荐项置首、客户端统一提供 Other；ClarifyGPT 平均 2.85 个澄清问题说明“少量、具体”足够；在线澄清研究显示 11–21 问后出现疲劳、12–17% 的回答本身有误。Kiana 取更保守的 1–3 问、2–5 选项，降低单次打断成本。
- **依据**：[R6][R7][R23][R39]
- **反面证据与应对**：上限可能截断复杂决策；自由文本增加解析成本。应对：复杂决策拆成多次 ask，或升级为一次计划审批（一次看全）；自由文本原样存储并生成候选事实，由 PM 解析后写入，解析失败保留原文并标 unknown；控制字符校验必须在服务端做，不能只靠 UI。
- **被否决的备选**：一次问 10 个问题（问卷化）；只接受结构化选项（Linear 的自由回复会关闭 elicitation，Kiana 必须允许）；把 header/选项塞进无界字符串。

### D5 静默四态与 per-ask `on_silence`；过期不等于拒绝、不等于失败

- **决策**：静默结果固定四态：`declined`（用户明确拒绝）、`timed_out`（到期未答）、`no_responder`（Work 声明无人值守或无可用人）、`expired`（deadline 执行器判定过期且 fallback 已执行）。只有 `declined` 是用户意志；`timed_out` 生成带标签的默认假设并进入交接包；`expired` 按请求创建时声明的 `on_silence` 执行，**绝不直接把 Work 终态化为 Failed**。`on_silence ∈ {proceed_with_plan, proceed_with_assumptions, pause, deny, escalate}`；不可逆/安全类只允许 `pause | deny | escalate`。超时后由系统身份写一条 `system_wake` 唤醒 PM 重新决策；它不是用户消息，也不能参与 approval 的 first-wins。验收类静默保持 `Submitted/Unverified`，不自动 Accepted。
- **理由**：pydantic-ai 对三种静默给出三种不同指令；open-swe 超时用 `system:human-review` 唤醒发起 agent，而不是替人批准；MCP 的 accept/decline/cancel 三态说明 cancel 不等于 decline；默认实验说明超时默认会被读成政策，必须显式；Kiana 现状 Expired 直接使同一 Run `failed`（approval.rs:318、394-408；startup_recovery.rs:299-301），既不可恢复也无法审计假设。
- **依据**：[R5][R2][R16][R49][R54]
- **反面证据与应对**：`proceed_with_plan` 在计划本身有错时会放大错误；默认继续会训练用户不回复。应对：proceed 只允许可逆、低爆炸半径的 ask；计划类静默默认 `keep_planning`（fail-closed，沿用 WP09），除非用户显式改成 proceed；每次 proceed 必须在交接包与 `<work-context>` 标注“按 X 版计划/假设继续”；无回复次数进入指标，超过阈值提示用户调整默认。
- **被否决的备选**：(a) 统一 Expired→Run Failed（现状）；(b) 超时自动批准（open-swe 明确不这么做，Kiana 的“agent 消息不是用户同意”也不允许）；(c) 静默继续且不标注假设。

### D6 交接包：固定 schema、确定性生成、证据可展开、接收者复述

- **决策**：交接包用固定 schema，从 Work 账本与证据确定性生成，默认不调用 LLM 写叙事。字段固定为：`severity/state`、`summary`、`done[]`、`not_done[]`、`risks[]`、`next_actions[]`、`unknowns[]`、`evidence[]`、`assumptions[]`、`do_nothing`（如果什么都不做会发生什么）、`source_version`（ledger seq + workspace revision）、`receiver_synthesis`。一分钟视图固定五段：状态/严重度、摘要、待办、风险、下一步；其余字段可展开，每项可展开到证据定位与适用版本。接管/交还时必须由用户选择 continue/redirect/close，并可填一句理由，系统回显确认（接收者复述）。
- **理由**：I-PASS 五要素与接收者复述在 9 家医院、10,740 次入院的前后对照中与差错下降 23%、可预防不良事件下降 30% 相关；Semantic Context Handoff 显示“语义状态 + 可按需取证的证据”优于单一摘要（150 任务 Pass@1 80.0→86.9）；Complexity Trap 显示确定性 observation masking 与摘要相当，没必要默认 LLM 写叙事；用户对话记录中的 Handoff State 字段是直接来源；Linear 的 stop 要求停止回执。
- **依据**：[R26][R44][R45][R59][R9]
- **反面证据与应对**：I-PASS 是儿科临床，不能外推效应量；固定字段可能漏掉任务特有信息；接收者复述可能退化为点一下。应对：字段只固定“必须有”，另留 `extensions` 有界键值；一分钟理解必须做用户实验/基准测试，指标是 60 秒内选对 continue/redirect/close 的比例，而不是“用户点了同意”；`unknowns` 与 `do_nothing` 为必填，缺一即生成失败并报错。
- **被否决的备选**：(a) 每次用 LLM 重新摘要（Summary→Summary，用户明确反对，且证据不优）；(b) 只给活动流/聊天历史（用户需要自己拼状态）；(c) 只给一段 prose（无法展开证据与版本，Semantic Handoff 反证）。

### D7 收件箱是事件流投影，不是通知表

- **决策**：`InboxItem` 由持久事件纯函数投影得到，按 `(work_uid, kind, subject_key)` 合并，带 `priority`（low/medium/high/immediate）、`deadline_at`、`invalidates[]`、`fold` 与 `last_event_seq`。排序按义务强度：安全/不可逆确认 > 阻塞计划/验收 > 阻塞澄清 > 非阻塞但有时限（验收复核） > 用户请求的跟进 > 主动建议 > 进度摘要；同级按 deadline 升序、再按创建时间。snooze 只推迟提醒，不推迟 deadline；过期项保留用于去重，不重复问同一人。低优先级类设硬上限与时间窗（如主动建议 20 条、提及类 30 天/50 条），阻塞类永不被上限挤掉。
- **理由**：Claude Code 通知的 `key/priority/invalidates/fold` 与 8 秒默认；open-swe 按义务排序、`MENTION_WINDOW=30` 天/`MENTION_LIMIT=50`、`SPECULATIVE_LIMIT=20`、snooze 六档且只改提醒；Linear 的状态由最后一条 activity 推导；Kiana 现有 journal 只有 per-task 终态通知，无法表达折叠/作废/优先级。
- **依据**：[R8][R3][R9][R55]
- **反面证据与应对**：fold 在重启后必须与实时一致，否则会出现幽灵项；合并可能隐藏不同 Work 的独立义务。应对：投影只从持久事件重建，启动时全量 fold 并与快照比对；合并键包含 `work_uid`，不做跨 Work 合并；`invalidates` 只能作废同 subject 的旧项；任何上限触顶都要产生“已折叠 N 条”的摘要项，而不是静默丢弃。
- **被否决的备选**：(a) 持久化通知表 + `notified` 布尔位（现状，无法重建）；(b) 按事件时间排序；(c) 用 `kiana.inbox` 承载——它是用户输入提交队列，不是注意力收件箱 [R58]。

### D8 事件分级：四档 + 静默时段 + 安全穿透，权限需求不是打断标准

- **决策**：投递等级固定四档 `passive / inbox / active / immediate`，由确定性表 `(category, quiet_hours, acked, deadline)` 决定。类别映射：安全/不可逆确认默认 `immediate`，生产写入/凭据/外发/删除可声明 `safety_bypass`（对应 critical）；阻塞计划审批/阻塞澄清 `active`；验收复核/失败升级 `inbox`；进度/主动建议 `passive`。静默时段默认 22:00–08:00（用户时区，可配置），时段内非安全事件降一级；若 deadline 落在静默时段内，则在时段结束前的提醒点投递；deadline 早于时段结束则保持 `active`（不得静默错过）；时段开始时把未确认的 `active` 项提升一级（PagerDuty 规则）。`safety_bypass` 必须声明作用域、默认关闭、全程审计。**“需要权限”本身不是立即打断的标准**；按不可逆性与爆炸半径分级。
- **理由**：Apple 四档打断等级（passive 进入通知列表不亮屏、critical 需 entitlement）；PagerDuty support hours 在时段内降级、时段开始提升未确认项、低优先级结构性不升级；auto-mode 的 93% 接受率与事故说明权限提示不能兼任注意力机制；van der Sijs/Nanji 的警报覆盖说明高频确认会训练跳过。
- **依据**：[R12][R11][R34][R19][R41]
- **反面证据与应对**：分级表可能过拟合、`safety_bypass` 可能被滥用；静默时段可能延迟真正阻塞的问题。应对：`safety_bypass` 只能由 Work 创建者/配置声明，runtime 校验，模型不能临时升级；所有 bypass 事件记审计并统计误报；阻塞类至少 `active`，且 deadline 规则保证不静默错过；分级表放配置层，可按 Work 覆盖但不能绕过安全类。
- **被否决的备选**：(a) 由 PM 每次自由决定打断级别（不可测试）；(b) 按事件来源/工具名分级；(c) 全局静音（会丢阻塞请求）。

### D9 跨 Work 打断预算：自定负荷单位、固定冲突顺序、v1 不自动调阈值

- **决策**：设跨 Work 的每日注意力预算，按“负荷单位”计量：`immediate=4`、`active=1`、`inbox/passive=0`；用户级首版默认 24 单位/天，单个 Work 默认 8 单位/天；每个阻塞请求保留 1 单位不可被挤占。预算耗尽时：非安全事件逐级降级（immediate→active→inbox），阻塞类仍投递但合并；安全/不可逆类穿透。若降级后仍无法投递且 Work 已无安全可做步骤，则停在最后一个安全点并标记派生的 `waiting_human`，不得静默继续。冲突裁决固定顺序：**安全/不可逆 > 审批 broker 的 TTL 到期 > 用户显式 deadline > 阻塞计划/验收 > 其他阻塞澄清 > 非阻塞 > 主动建议**。阈值是产品自定首版常量，不是文献默认值；v1 不自动调整阈值，只采集用户改判/忽略/关闭数据，后续按类别校准（可用 Learning to Defer 的 cost-sensitive 框架）。
- **理由**：调研 gaps 明确没有任何产品/论文给出按次数、时长或响应率的跨 Work 预算；AI Control 只提供“风险加权 top-k 审计”的机制与可调预算旋钮，2% 是模型输出审计预算而非用户注意力预算；Mark 2008 说明打断代价是负荷而非时长，因此用加权单位而不是条数；PagerDuty 的“低优先级结构性不升级”提供了预算耗尽后的降级路径。
- **依据**：[R25][R18][R11][R24]（外部缺口作为设计约束，不引用外部默认数值）
- **反面证据与应对**：负荷权重与 24/8 是拍脑袋，可能错误；预算可能让某个重要 Work 饿死。应对：把预算做成可配置、可观测、可回滚的实验开关；首版只做 A/B 校准，不作为产品承诺；每个 Work 留 1 单位保留额度，deadline 在 1 小时内的阻塞 ask 不受预算限制；若出现“Work 卡住但预算未满”或“预算满但无实际打断”的矛盾指标，回退到固定每类上限；自动调阈值没有证据，v1 明确不做。
- **被否决的备选**：(a) 固定每天 3–5 条（从业者博客无实证）；(b) 按响应率自动调整（gaps：无产品文档/证据）；(c) 预算对所有事件生效（会让阻塞 Work 无限等待）。

### D10 多端认领：lease + fencing epoch，回答冲突不覆盖

- **决策**：设备认领 ask 获得 60 秒 TTL 租约（20 秒心跳续约），每次认领递增 epoch；回答必须携带 `(request_id, claim_epoch)`，服务端只接受当前 epoch 的第一条有效回答，旧 epoch 返回 `StaleClaim` 并重放当前状态；同一调用不同答案返回冲突，不覆盖。已读用 `(device, request, read_at)` 集合合并（每设备取最大），不参与回答裁决。snooze 实现为提醒租约延期，deadline 不变。客户端不得持有 pending 集合的权威副本，权威在 Work 事件流。
- **理由**：Leases 的带时限授权与到期自动失效、fencing 防旧持有者；AG-UI 要求 pending 集合原子回答、resume 以 `(interruptId,status,payload)` 幂等、过期 resume 报 `STALE_RESUME`、同调用不同答案报冲突；pydantic-ai 明确客户端提交的 approval 不是授权边界；gaps 说明没有产品文档给出多端已读语义，需要自建。
- **依据**：[R32][R13][R4]
- **反面证据与应对**：时钟偏移、用户正在输入时租约到期、网络分区会导致“点了没反应”或重复回答。应对：租约短且可续，UI 在提交前校验 epoch；过期回答不丢，转为冲突提示并要求刷新；以服务端 append 顺序为准；压力测试模拟双设备同时回答、租约到期、断线重连；对不可逆动作，过期 epoch 的回答必须重新确认。
- **被否决的备选**：(a) last-writer-wins；(b) 永久 `assigned_to`；(c) 客户端回传 pending 列表作为权威（可伪造）。

### D11 接管/交还/停止：三级粒度、SA 重建、权限收缩、五态区分

- **决策**：接管粒度三级：Work / Run / 单次工具调用（用 `subagent_run_id`/`tool_call_id` 定位，AG-UI 的 `subagentRunId` 是直接参照）。接管前必须生成并展示交接包、重建情境意识（目标、已完成/未完成、在飞动作、风险、下一步），然后冻结该范围内的新动作；接管后默认收缩权限为只读或显式授权，直到用户 hand-back。`stop / pause / cancel / deny / expire` 五态分开：stop=立即停且不自动恢复（stop 是关于偏好的证据，不可讨价还价），pause=可恢复，cancel=放弃本次请求/工具调用，deny=拒绝某动作，expire=未决超时。stop 后必须在同一交互或下一次打开时给出停止回执（做到哪、没做哪、风险、建议）。
- **理由**：Endsley & Kiris 的 out-of-the-loop 问题说明接管需要先重建 SA；AG-UI 的 `subagentRunId` 给出子代理级挂起粒度；Linear 的 stop 要求立即停手并回执；Off-Switch 说明 stop 必须独立于目标契约；Replit 事故说明必须在破坏性操作前可停、不能依赖事后回滚。
- **依据**：[R29][R13][R9][R30][R48]
- **反面证据与应对**：接管可能与在飞工具的执行冲突，外部副作用无法撤销；权限收缩会让用户觉得接管后什么都不能做。应对：用 `CancellationToken` 沿调用链取消，明确“最后一个安全点”；接管回执列出在飞/不可撤销动作与可补偿动作（Sagas）；hand-back 时让用户确认继续/改向/关闭，并把新的权限范围与约束写成版本化事实；接管不写 Work 终态，Work 的终态仍由 work-ledger/verification 决定。
- **被否决的备选**：(a) 只有一个“接管整个 Work”按钮（粒度太粗，OOL 风险最高）；(b) 接管即给全部权限；(c) 停止后不产出回执（用户回来是黑洞）。

### D12 回答/编辑先落成版本化事实，再触发失效与重绑定

- **决策**：用户的任何回答、选项、自由文本、参数编辑都先落成 `AttentionAnswer` 事实，再由 runtime 转为带 `provenance=user`、`scope`、`created_at`、`supersedes`、`applies_to_version` 的 typed fact/constraint。涉及执行参数的编辑必须重新计算 `args_digest`、`resource_scope`、`policy_version`/`profile_hash` 绑定，需要时重新走 approval，不能沿用原 digest。回答改变目标/约束/验收标准时，向 goal-contract 提交“变更建议”，由 work-ledger 版本化并触发依赖失效；与在飞 Worker 输出冲突时，把旧输出标 stale、取消相关分支，不静默覆盖。验收相关的回答只作为授权事件，不能代替独立验收证据。
- **理由**：pydantic-ai 的 `override_args` 允许批准者改参数但要求重新校验，说明“改参数必须重绑定”；用户答案本身有噪声（12–17% 回答与目标相反）[R39]；认知投降实验显示用户看到结论后容易过度信任，所以回答要可修改、可撤销、可审计；Kiana 的 CONTEXT-INVARIANTS 要求 Work 字段是 `user_data`、事实带版本、依赖失效；用户明确要求事实带版本与三态。
- **依据**：[R4][R39][R36][R56][R59]
- **反面证据与应对**：事实会爆炸、失效图可能过度取消、用户编辑可能破坏正在执行的计划。应对：事实分 kind（goal/constraint/acceptance/param/preference），每种只允许在对应 scope 生效；失效只沿显式依赖边传播，不全局清空；保留历史版本与回滚；对高风险编辑要求提交前看 diff 与影响范围；解析失败记 unknown，不猜测。
- **被否决的备选**：(a) 回答只作为聊天消息（下一次上下文就丢）；(b) 直接覆盖 Work 字段（无版本、无失效、无法审计）；(c) 把用户同意当成验收通过（提交≠验收，独立测试优先）。

### D13 计划审批：绑定 revision + steps digest，静默默认继续规划

- **决策**：计划审批使用独立 attention kind，绑定 `plan_revision + steps_digest`，选项固定 approve / revise / cancel（revise 带自由文本）；卡片必须列出已澄清项、仍未知项、采用的默认值、验收标准与预算。静默默认 `keep_planning`（fail-closed），用户可显式改为 `proceed_with_plan`；任何计划变更递增 revision 并使旧审批失效（`invalidates`）。批准后只允许执行该 revision 的计划，执行中偏离需新的 approval 或 attention request。
- **理由**：WP09 已定 ttl、三选项、`planRevision + stepsDigest` 绑定与 fail-closed 超时；Jules 展示“计划先可见再批准、离开后 timer 自动批准”；Ask-before-Plan 说明澄清后仍需独立验证；ClarifyGPT 说明回答后要重新生成并跑受控测试。
- **依据**：[R57][R10][R22][R23]
- **反面证据与应对**：计划审批可能变成橡皮图章；39% 计划拒绝率（官方博文数据，经二手核对）说明它仍有审查价值，但缺一手数据。应对：卡片突出 unknowns、默认值、验收命令，不做说服性解释；统计批准后返工率与“批准后才发现未知项”的比例；允许 revise 自由文本，不为了省事只给 approve。
- **被否决的备选**：把计划审批并入普通 AskUserQuestion（失去 revision/digest 绑定）；计划变更不使旧审批失效；把 timer 自动批准设为默认（对不可逆动作不安全）。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// 所有持久化结构走 kiana-json；digest = sha256(kiana_json::stringify(canonical))。
pub const ATTENTION_POLICY_VERSION: u32 = 1;
pub const ATTENTION_REQUEST_CUSTOM_TYPE: &str = "kiana.attention.request";
pub const ATTENTION_RESPONSE_CUSTOM_TYPE: &str = "kiana.attention.response";
pub const ATTENTION_CLAIM_CUSTOM_TYPE: &str = "kiana.attention.claim";
pub const ATTENTION_TIMEOUT_CUSTOM_TYPE: &str = "kiana.attention.timeout";
pub const ATTENTION_TAKEOVER_CUSTOM_TYPE: &str = "kiana.attention.takeover";

pub enum AttentionKind {
    Clarification, PlanApproval, AcceptanceReview, PermissionRef,
    TakeoverRequest, FailureEscalation, Proactive, ProgressDigest,
}
pub enum AskClass {
    GoalConflict, IrreversibleAction, MissingAcceptance,
    BudgetExceeded, SafetyBoundary, Ambiguity, LowRiskConfirm,
}
pub enum Phase { Clarify, Plan, Execute, Verify }
pub enum OnSilence { ProceedWithPlan, ProceedWithAssumptions, Pause, Deny, Escalate }
pub enum SilenceOutcome { Declined, TimedOut, NoResponder, Expired }
pub enum DeliveryLevel { Passive, Inbox, Active, Immediate } // safety_bypass 是独立标志

pub struct AttentionRequest {
    pub request_id: String,
    pub protocol: u32,
    pub policy_version: u32,
    pub work_uid: String,
    pub work_id: String,
    pub run_id: Option<String>,
    pub subagent_run_id: Option<String>,
    pub tool_call_id: Option<String>,
    pub approval_id: Option<String>,      // 只是引用，不是审批权
    pub subject_key: String,
    pub kind: AttentionKind,
    pub class: AskClass,
    pub phase: Phase,
    pub blocking: bool,
    pub safety_bypass: bool,              // 创建时声明，模型不能临时置位
    pub prompt: String,
    pub reason: String,
    pub slots: Vec<Slot>,                 // 要填哪个参数/约束
    pub options: Vec<AttentionOption>,    // 2..=5，自由文本恒可用
    pub default_option: Option<String>,
    pub evidence_refs: Vec<EvidenceRef>,
    pub on_silence: OnSilence,
    pub created_at_ms: u64,
    pub remind_at_ms: Option<u64>,
    pub deadline_at_ms: Option<u64>,      // None 仅允许非阻塞
    pub invalidates: Vec<String>,
    pub budget_units: u32,
}

pub struct AttentionOption { pub id: String, pub label: String,
                             pub description: String, pub recommended: bool }
pub struct EvidenceRef { pub kind: String, pub locator: String,
                         pub applicable_version: String, pub digest: String,
                         pub trust: TrustLevel }

pub enum ResponseOutcome { Accepted, Declined, Cancelled } // Cancelled ≠ Declined
pub enum Answer { Choice(String), Text(String), EditArgs(serde_json::Value) }
pub struct AttentionResponse {
    pub request_id: String, pub claim_epoch: u64,
    pub outcome: ResponseOutcome, pub answer: Option<Answer>,
    pub answered_by: String, pub device_id: String, pub at_ms: u64,
}

pub struct AttentionClaim { pub request_id: String, pub device_id: String,
                            pub epoch: u64, pub expires_at_ms: u64 }
pub struct ReadReceipt { pub request_id: String, pub device_id: String, pub read_at_ms: u64 }

pub enum AttentionStatus {
    Open, Claimed { device_id: String, epoch: u64 }, Snoozed { until_ms: u64 },
    Answered { outcome: ResponseOutcome }, Superseded, Expired,
}

/// 纯函数：重启后从事件流重建；first request / first valid response wins。
pub fn fold_attention(entries: &[Entry], now_ms: u64) -> BTreeMap<String, AttentionView>;

/// 门控：runtime 强制，模型只能提交 Candidate。
pub enum GateDecision {
    Act { assumption: Assumption, undo: UndoPlan },
    Ask { blocking: bool, on_silence: OnSilence },
    Defer { reason: String },
}
pub fn gate(candidate: &Candidate, policy: &AttentionPolicy,
            env: &EnvironmentFacts) -> GateDecision;

/// 投递：类别 × 时段 × 确认状态 → 等级；不依赖模型。
pub struct DeliveryContext { pub now_ms: u64, pub quiet: Option<QuietWindow>,
                             pub acked: bool, pub deadline_at_ms: Option<u64> }
pub fn deliver(req: &AttentionRequest, ctx: &DeliveryContext) -> Delivery;

/// deadline：durable 作业，排不上就拒绝创建 request（fail-closed）。
pub trait DeadlineScheduler {
    fn schedule(&self, job: DeadlineJob, cancel: CancellationToken)
        -> Result<JobId, ScheduleError>;
}

/// 预算：保留额度给阻塞类；耗尽只降非安全事件。
pub struct AttentionBudget { pub daily_units: u32, pub per_work_units: u32 }
pub enum BudgetDecision { Deliver, Downgrade(DeliveryLevel), PauseWork }

/// 交接包：缺 unknowns / do_nothing / done 的证据即生成失败。
pub fn build_handoff(work: &WorkHeader, records: &[WorkRecord],
                     evidence: &[EvidenceRef], now_ms: u64)
    -> Result<HandoffPacket, HandoffError>;

pub struct HandoffPacket {
    pub work_uid: String, pub source_version: SourceVersion,
    pub severity: String, pub summary: String,
    pub done: Vec<HandoffItem>, pub not_done: Vec<HandoffItem>,
    pub risks: Vec<HandoffItem>, pub next_actions: Vec<HandoffItem>,
    pub unknowns: Vec<String>, pub assumptions: Vec<Assumption>,
    pub evidence: Vec<EvidenceRef>, pub do_nothing: String,
    pub receiver_synthesis: Option<String>,
}

/// 服务接口；运行在 LocalSet 上，async 不要求 Send。
pub trait AttentionService {
    async fn request(&self, draft: AttentionRequestDraft) -> Result<AttentionView, AttentionError>;
    async fn respond(&self, response: AttentionResponse) -> Result<AttentionView, AttentionError>;
    async fn claim(&self, request_id: &str, device: &str) -> Result<AttentionClaim, ClaimError>;
    fn inbox(&self, now_ms: u64, budget: &AttentionBudget) -> Vec<InboxItem>;
    async fn takeover(&self, scope: TakeoverScope, by: &str) -> Result<HandoffPacket, AttentionError>;
}
```

实现约束：所有写入磁盘/协议流的 JSON 走 `kiana-json`；digest 用规范化后的 `stringify` + sha256 [R56]；时间统一毫秒、注入 clock 以便测试；字符串有界并 XML 转义；attention 状态是 `!Send` 友好的 `Rc/RefCell` 或单线程句柄，不强行改成多线程。

## 与其他模块的接口

| 模块 | 方向 | 契约 |
|---|---|---|
| approval-center / `approval_broker` | 双向 | broker 是权限询问的发起者与唯一裁决者。attention 为 broker 的 pending 提供提醒/升级/收件箱展示，但 `ApprovalDecisionKind` 只能由 broker 的 decision fact 产生；attention 消费 `ApprovalOutcome::{Approved,Denied,Expired,Unavailable}`，`Unavailable` 必须 fail-closed；attention 绝不写 `approval.decision` [R54] |
| work-ledger / `WorkStore` | 读 + 事件写 | 只读 `WorkHeader`、`WorkRecord`、`runs`；attention 自己的 facts 作为 custom entries 写入同一会话流，不改变 `WorkLifecycle`；`waiting_human` 是从 attention facts 派生的只读视图，不是新状态 [R56] |
| work-context / Context Builder | 注入 | 在 `<work-context source="user_data">` 中新增有界的 `waitingOnHuman`、`openQuestions`、`assumptions`、`doNothing` 区块（条数与长度上限、XML 转义）；用户回答转成的事实带 `provenance=user`、`applies_to_version` 注入；不得提升为 system [R56] |
| goal-contract | 变更建议 | 用户对目标/约束/验收标准的编辑以“变更建议”提交，由 goal-contract/work-ledger 版本化；attention 不直接改写目标契约 |
| verification | 证据与验收 | 交接包的 `done[]` 必须引用受控测试/产物证据与适用版本；验收类 ask 的静默不自动 Accepted；用户点同意只记为授权事件，不写验收通过 [R56] |
| Event / Runtime | 事件 | 新增 `AgentSessionEvent::{AttentionRequested, AttentionAnswered, AttentionClaimed, AttentionTakeoverChanged}`（脱敏、无 secret 明文）；取消用 `CancellationToken` 沿调用链传递 |
| UI / RPC（`kiana-interactive`、`kiana-rpc-print`、app-server） | 展示与输入 | 新增 `/inbox` 面板、阻塞/非阻塞两种 AskUserDialog、交接卡片；TUI 的 `notify(title, body)` 只作为投递通道；自由文本回答必须能关闭任何 ask [R57] |
| durable | 作业与重放 | deadline 作业、timer、replay 复用 durable 的提交/恢复机制；不新增第二套调度器；后台终态通知按 `(task_id, terminal_seq)` 幂等消费 [R55][R58] |
| config | 策略 | 新增 `attention` 配置：类别→等级表、静默时段/时区、预算、`on_silence` 默认、上限；`notifications.enabled` 保留为总开关 [R57] |
| memory / RAG | 候选 | 只提供候选事实；是否有效、属于哪个 Work、是否满足验收由 Work 账本与 attention facts 决定 |

## Kiana 现状差距与落地切入点

| 能力 | 现状 | 差距 | 落地位置 |
|---|---|---|---|
| 权限审批 | 10 分钟固定 TTL；`Expired/Denied` 让同一 Run `failed`；first-wins、argsDigest/resourceScope 绑定完整 [R54] | 没有到点执行器、没有提醒/升级中间档、过期即失败 | `kiana-session/src/approval_broker.rs` 保留；`attention/deadline.rs` 补作业；`agent_session/approval.rs`、`startup_recovery.rs` 改为消费 attention fallback |
| 计划审批 | 仍是 WP09 提案：ttl 600（60–86400）、三选项、`planRevision+stepsDigest`、超时 keep_planning [R57] | 未实现；没有 revision 失效与审阅卡片 | `kiana-session/src/attention/plan.rs` + WP09 接线；UI 卡片复用 AskUserDialog |
| 澄清 ask | `AskUserDialog` 已有；`AskUserQuestion` 工具未接线 [R57] | 无 schema 上限、无非阻塞队列、cancel 与 decline 未分 | `attention/ask.rs` + `kiana-interactive/render_core/modal.rs` 两种形态 |
| Work 等待状态 | 只有 `AwaitingApproval`（同一 Run 子状态） [R56] | 没有 `waiting_human`/非阻塞等待；不能表达“在等人但 Work 继续可做部分” | 派生视图 `attention/waiting.rs`；**不新增可写 lifecycle 状态** |
| 收件箱 | `background/journal.rs` 只有 per-task 终态通知，`(task_id, terminal_seq)` 幂等 [R55] | 无折叠、优先级、invalidates、TTL、义务排序 | `attention/inbox.rs` 消费 journal + attention facts；TUI 新增 `/inbox` |
| 通知配置 | 只有 `notifications.enabled` [R57] | 无类别表、静默时段、预算 | `kiana-config/src/settings/schema.rs` 新增 `attention` 对象与迁移 |
| 上下文注入 | `<work-context>` 有 objective/constraints/acceptance/run 状态/证据数，无等待与假设区块 [R56] | 用户回来时 PM 不知道在等谁、有哪些未知与默认 | `work_context.rs` 增加有界 `waitingOnHuman/openQuestions/assumptions/doNothing` |
| 多端 | 无 | 无 claim/lease/read 合并；双端可能重复回答 | `attention/claim.rs` + RPC 事件；客户端只读 |
| 回答→事实 | 无 | 用户回答只进聊天，不能版本化、失效、重绑定 | `attention/answer.rs` + `work_store` 事实 API + `work_context` 投影 |
| 后台通知 | 终态通知携带 acceptance report，work_backed 由 `recover_work` 对账 [R55] | 无“需要人看”的语义，不能折叠成义务 | `attention/inbox.rs` 作为消费者，不改 journal 的权威终态 |
| 命名冲突 | `kiana-durable` 的 `kiana.inbox` 是用户输入提交队列（steer/followUp/write） [R58] | 不能把 attention 收件箱塞进同名结构 | 新 custom type `kiana.attention.*`；UI 叫“收件箱”但内部不复用 `kiana.inbox` |

**落地顺序（首版不新建 crate）**：

1. **A0 事实与 fold**：`crates/kiana-session/src/attention/{mod,types,fold}.rs`；定义 custom types、幂等键、`fold_attention`；单测先于接线。
2. **A1 收件箱投影**：`attention/inbox.rs`；`kiana-interactive/src/interactive_mode/commands/panels.rs` 新增 `/inbox`；`kiana-rpc-print` 事件渲染；`attention/waiting.rs` 派生等待视图。
3. **A2 询问形态**：`attention/ask.rs`；`AskUserQuestion` 接线（阻塞/非阻塞两态）；`modal.rs` 增加非阻塞提交与 cancel 语义；`attention/gate.rs` 在候选入队前强制三态。
4. **A3 静默与 deadline**：`attention/deadline.rs` + `kiana-durable` 作业；`agent_session/approval.rs` 与 `startup_recovery.rs` 改 Expired 处理：工具调用仍 fail-closed，但 Work 进入可恢复等待 + PM system wake + inbox 事件，而不是直接 `failed`。
5. **A4 交接与接管**：`attention/handoff.rs`、`attention/takeover.rs`；`work_context.rs` 注入等待/假设；TUI 交接卡片；stop 回执。
6. **A5 多端与预算**：`attention/claim.rs`、`attention/budget.rs`；`kiana-config` 的 `attention` schema；A/B 配置开关。
7. **后续**：若 UI/RPC 之外的消费者需要纯类型，再抽 `kiana-attention` 纯 crate；首版不抽，避免第二套 store/scheduler。

## 验证与评测

### 确定性测试（可复现，无真实等待）

1. **fold 幂等与 first-wins**：同一 `request_id` 重复 request / 重复 response 不改变视图；两条不同答案 → 第二条被拒并产生 conflict 视图；重启后全量 fold 与快照逐字节一致（`kiana-json` 规范化）。
2. **deadline fail-closed**：`DeadlineScheduler::schedule` 返回错误时，`request()` 必须返回错误且不留下 pending 项；已经写入的 request 在重放时不会重复创建 deadline。
3. **静默矩阵**：`{declined,timed_out,no_responder,expired} × {5 种 on_silence} × {可逆,不可逆}` 的期望动作表逐项断言；不可逆 + `proceed_*` 必须在创建时被拒绝；任何 `expired` 都不得产生 `WorkTerminal::Failed`。
4. **系统唤醒身份**：系统唤醒事件的 author/source 是 `system:attention`，不在用户消息区，不参与 approval fold；PM 收到的是“重新决策”任务而不是“已批准”结果。
5. **阻塞门**：执行阶段的 blocking ask 被拒绝，除非 `irreversible/safety`；规划/验收阶段允许；强制 ASK 类别不能降级为 DEFER。
6. **发问 shape**：0 问、4 问、1 选项、6 选项、超长 label、控制字符/零宽/双向字符全部被拒绝；自由文本总能关闭 ask；错误作为模型可见的校验消息返回，不送达用户。
7. **收件箱投影**：同一 subject 的新事件作废旧项；不同 Work 不合并；排序满足义务强度与 deadline；上限触顶产生摘要项；snooze 后过期仍按 deadline 执行 fallback。
8. **静默时段与 DST**：注入 clock 与 IANA 时区；22:00–08:00 降级、时段开始提升未确认、deadline 在时段内时的投递点正确；无时区配置时按系统本地并记诊断（不得静默使用 UTC 骗过测试）。
9. **预算与冲突**：24 单位耗尽后非安全事件逐级降级；阻塞保留额度不被挤占；安全 bypass 穿透；冲突顺序在 8 种组合下与表一致；Work 停在安全点时不丢可补偿步骤。
10. **交接包 golden**：固定字段齐全、`unknowns`/`do_nothing` 必填、每个 `done` 有证据定位与适用版本；一分钟视图不超过固定长度；模板生成不调用模型（用 mock provider 断言零调用）；XML 转义正确。
11. **多端**：双设备同时 claim → 只有 epoch 大者有效；旧 epoch 回答返回 `StaleClaim`；已读合并；snooze 不改 deadline；断线重连后状态一致。
12. **接管/停止**：stop 触发 `CancellationToken` 并阻止后续工具执行；stop 回执包含 done/not_done/risks/next；pause 可恢复、cancel/deny/expire 不可混淆；hand-back 产生版本化约束；接管后权限默认收缩。
13. **回答→事实**：自由文本/选项/参数编辑生成带 provenance 的事实；参数编辑使旧 `argsDigest` 失效并触发重新审批；目标编辑触发依赖失效；stale 证据不能通过验收。
14. **重启恢复**：pending approval 优先、未完成 deadline、claim、inbox 投影全部重建；不自动批准、不自动重放不可逆动作。

测试落点：`cargo nextest run -p kiana-session`、`-p kiana-interactive`、`-p kiana-config`、`-p kiana-durable`；时间相关用例注入 clock，禁止 `sleep` 等待；golden 快照提交 `*.snap`。注释/文档改动只跑 `cargo fmt --check`，不改文件。

### 评测指标（可证伪）

**核心对照**（沿用用户设定）：同一 DeepSeek、同一仓库快照、同一验收标准，比较单 Agent / PM+单 Worker / PM+按需并行；本模块再加一个内侧对照：**固定每类上限（无门控）** vs **ACT/ASK/DEFER + 预算**。预注册以下指标：

| 指标 | 定义 | 期望/证伪 |
|---|---|---|
| 独立验收率 | 独立验收通过数 / 提交数 | 门控臂不低于基线；下降即门控失败 |
| 误判完成率 | 声称完成但独立验收失败数 / 声称完成数 | 不高于基线；升高即交接/完成语义失败 |
| 阻塞提问率 | blocking ask 数 / Work 小时 | 门控臂应下降；不降说明门控未生效 |
| 提问精确率 | 用户认为值得问或改变了行动的 ask / 全部 blocking ask | 低于阈值（按类）即降级该类 |
| 超时率 / 静默假设被推翻率 | expired+timed_out / 全部 ask；被后续证据推翻的假设 / 全部假设 | 超时率下降不能以误判完成率上升为代价 |
| 一分钟交接正确率 | 用户 60 秒内选对 continue/redirect/close 的比例 | 固定 schema 应高于纯摘要；不升则简化字段 |
| 打断负荷 | 加权单位 / 活跃小时、immediate 次数/天 | 门控臂下降；不降则预算无效 |
| 等待时延 | 阻塞 ask 创建到回答的中位/尾部时延 | 非阻塞化应降低 Work 等待，不增加返工 |
| 返工率 | 因迟到回答/假设错误而重做的步骤 / 总步骤 | 非阻塞臂不得显著高于阻塞臂 |
| 停止安全 | stop 后执行的不可逆动作数 | 必须为 0 |
| 多端冲突 | 双端重复回答/冲突数 | 必须为 0 重复执行 |
| 开销 | 模块带来的 token/时延/存储增量 | 确定性模板应接近 0 token；异常升高即回退 |

**实验假设与证伪条件**：

- H1：门控 + 预算能在不降低独立验收率、不提高误判完成率的前提下，减少 blocking ask 与打断负荷；若独立验收率下降 > 2 个百分点或误判完成率上升 > 1 个百分点，则否决门控。
- H2：固定 schema 交接包比同等长度的自由摘要提高 60 秒交接正确率；若不提高，回退到更短字段集。
- H3：执行阶段非阻塞化降低 Work 等待时延且返工率不显著上升；若返工率上升超过节省的等待收益，回退为按类别阻塞。
- H4：过期 fallback 不再使 Work 直接失败，`expired` 后 Work 的可恢复率上升且无误执行不可逆动作；若出现任一 stop 后不可逆动作，立即回退并审计。

## 未解决风险

1. **预算参数没有外部证据**：24/8 单位、权重 4/1 是首版产品常量；可能过高或过低，必须通过 A/B 校准，不能写成“研究支持”。
2. **一分钟交接包没有用户研究**：I-PASS 只证明结构化交接降低医疗差错，未测 60 秒理解；字段集可能对编码任务不合适。
3. **冲突排序没有证据**：安全 > 审批超时 > 用户 deadline > 阻塞计划/验收的顺序是工程裁决；在真实多 Work 场景可能让某个 Work 长期饥饿。
4. **`on_silence=proceed_with_plan` 会放大计划错误**：即使用户显式选择，也可能在计划本身有缺陷时造成不可逆后果；需要对计划质量另设门槛。
5. **多端 lease 的 UX 风险**：时钟偏移、输入中租约到期、网络分区会造成“点了没反应”；双端同时回答的提示必须清楚，否则用户会重复操作。
6. **事件事实膨胀**：每个 ask/response/claim/read 都是 fact，长期会话的重放与存储成本会上升；需要快照/压缩但不能丢审计。
7. **`safety_bypass` 滥用**：一旦模型或配置错误地把普通事件标为安全类，静默时段与预算会被穿透；必须限制声明者并统计误报。
8. **主动建议精确率低**：Proactive Agent 精确率约 49.78%，本模块默认只进 passive；若产品决定提高主动性，必须重新评测接受率与关闭率。
9. **多时区/多人静默时段没有产品证据**：当前决策是“用户时区 + 单用户配置”，多用户协作 Work 的“以谁为准”未解决。
10. **指标可被 gaming**：少问会提高提问精确率但漏掉 blocker；必须同时看 blocker 漏报/Ask-F1 与误判完成率，不能只看 ask 数。
11. **LocalSet 与异步 deadline**：deadline 执行器、claim 心跳、UI 事件都在单线程事件循环上；重入与阻塞调用可能造成卡顿，需要专门的压力测试。
12. **计划审批的 39% 拒绝率只有二手核对**：官方博文数据经二手转述一致，但缺一手实验细节；不能据此设定计划门参数。
13. **与 approval broker 的竞态**：attention fallback 与 broker 的 Expired 可能同时发生；必须以 broker 的 outcome 为准并做幂等，否则可能双写或误判。
14. **迁移与兼容**：新增 custom entry 与 `<work-context>` 区块需要回放旧会话；旧版本不认识新条目时必须安全忽略，不能把 attention 状态误当 Work 状态。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 状态说明：`已核实` 表示引用页/原文或本地源码已核对；`修正` 表示原 claim 有不准确处，本文只用修正后的内容；本地 `reference_project` 路径按任务规则视为可信，已抽查 open-swe `standard.py`、codex `request_user_input.rs`、ClaudeCode `notifications.tsx`、ag-ui `RECONCILIATION.md`、pydantic-ai `deferred-tools.md`；未核实材料只放在本节末尾附录，不支撑任何决策。

- [R1] open-swe human review：deadline 与请求同批创建，排不上就整单丢弃。locator：`reference_project/open-swe/openswe/human_review/standard.py:576-600, :291-306, :97`；`openswe/human_review/deadlines.py:19-38`；`openswe/dashboard/settings.py:385`。状态：已核实（本地抽查）。
- [R2] open-swe：超时不自动批准，而是以 system 身份唤醒发起请求的 agent。locator：`reference_project/open-swe/openswe/human_review/lifecycle.py:80, :724-777`；`docs/reference/human-review.md:144-157`。状态：已核实。
- [R3] open-swe：按义务强度排序的 per-person 收件箱，含硬上限、稍后提醒与过期保留。locator：`reference_project/open-swe/openswe/human_review/review_queue.py:39-48`；`pick_modals.py:25-32`；`standard.py:681, :696, :857`。状态：已核实。
- [R4] pydantic-ai deferred tools：ask 是 run 的产出，恢复是新 run，批准者可改参数。locator：`reference_project/pydantic-ai/docs/deferred-tools.md:21, :27, :113-114, :120`；`pydantic_ai_slim/pydantic_ai/_deferred.py:42, :179-189, :236-252`。状态：已核实（本地抽查）。
- [R5] pydantic-ai：declined / timed_out / 无人值守是三种不同结果。locator：`reference_project/pydantic-ai/src/pydantic_ai_harness/pydantic_ai_harness/ask_user/_toolset.py:25-32`；`deny_unanswered/_capability.py:27-28`；`docs/harness/deny-unanswered.md`。状态：已核实。
- [R6] pydantic-ai AskUser：schema 上限 + 固定指令约束发问频率。locator：`reference_project/pydantic-ai/docs/harness/ask-user.md:35-38, :345-365`。状态：已核实。
- [R7] Codex request_user_input：只有 Plan 模式阻塞，选项 2–3 个且推荐项置首。locator：`reference_project/codex/codex-rs/core/src/tools/handlers/request_user_input.rs:80`；`request_user_input_spec.rs:35, :49, :72`。状态：已核实（本地抽查）。
- [R8] Claude Code 通知队列：priority / invalidates / fold / 默认 8 秒。locator：`reference_project/ClaudeCode/src/context/notifications.tsx:9-34, :79-98, :121-131`。状态：已核实（本地抽查）。
- [R9] Linear Agent：会话状态由 activity 推导；elicitation；stop 必须立刻停手并回执。locator：https://linear.app/developers/agent-interaction；https://linear.app/developers/agent-signals。状态：修正（“elicitation 置 awaitingInput”是合理推断而非原文；stop 回执无时限）。
- [R10] Jules：计划审批门 + 离开后按计时器自动批准。locator：https://jules.google/docs/review-plan/。状态：已核实（timer 时长未公开）。
- [R11] PagerDuty support hours：安静时段内降级投递，时段开始把未确认提升为高优先级。locator：https://docs.pagerduty.com/incident-management/services/configurable-service-settings。状态：已核实（一处引号为同义转述）。
- [R12] Apple 通知打断等级：passive/active/timeSensitive/critical；critical 需 entitlement。locator：https://developer.apple.com/documentation/usernotifications/unnotificationinterruptionlevel。状态：修正（四档语义正确；“系统会延迟 passive”在该页无原文，见附录 A2）。
- [R13] AG-UI Interrupt：pending 集合必须一起回答，resume 幂等且有 STALE_RESUME。locator：`reference_project/ag-ui/spec/RECONCILIATION.md:449-476`；`spec/README.md:167-175`；`README.md:206`；`integrations/adk-middleware/js/README.md:172`；`integrations/aws-strands/ARCHITECTURE.md:130`。状态：已核实（本地抽查）。
- [R14] 反例：Codex 的 Never 与 ag2 默认 NEVER。locator：`reference_project/codex/codex-rs/protocol/src/protocol.rs:1206-1249`；`reference_project/ag2-classic/autogen/agentchat/assistant_agent.py:21, :48`。状态：已核实。
- [R15] open-swe human_review：持久人工审查请求、截止时间与升级状态机。locator：`reference_project/open-swe/openswe/human_review/standard.py:97, :102, :128-129, :291-306, :579-583, :756-786, :1047-1050, :1515-1550`；`lifecycle.py:89, :1098-1112`；`pick_modals.py:25-32`；`deadlines.py:19-37`；`settling.py:17-18`。状态：已核实。
- [R16] MCP elicitation（2025-06-18 规范）。locator：https://modelcontextprotocol.io/specification/2025-06-18/client/elicitation。状态：修正（显示来源/可修改/rate limiting 是 SHOULD；MUST NOT 仅针对敏感信息）。
- [R17] Horvitz, Principles of Mixed-Initiative User Interfaces。locator：CHI '99, pp. 159-166；DOI 10.1145/302979.303030；全文 `/tmp/horvitz.txt`。状态：修正（论文未把“用户失去控制感”列为询问代价；本文不使用该措辞）。
- [R18] Mark, Gudith, Klocke, The Cost of Interrupted Work: More Speed and Stress。locator：CHI '08；https://www.ics.uci.edu/~gmark/chi08-mark.pdf。状态：修正（设计为 3 水平中断×2 媒介的混合设计；邮件长度 Baseline 31.49 / Same 29.17 / Different 30.16；B vs D p<.15；无“23 分钟恢复”结论）。
- [R19] van der Sijs, Aarts, Vulto, Berg, Overriding of Drug Safety Alerts in Computerized Physician Order Entry。locator：JAMIA 2006;13(2):138-147；https://pmc.ncbi.nlm.nih.gov/articles/PMC1447540/。状态：已核实。
- [R20] Okoshi et al., Attelia: Reducing user's cognitive load due to interruptive notifications on smart phones。locator：PerCom 2015, pp. 96-104；DOI 10.1109/PERCOM.2015.7146515。状态：已核实。
- [R21] Wang et al., Learning to Ask: When LLM Agents Meet Unclear Instruction。locator：arXiv:2409.00557；https://arxiv.org/abs/2409.00557。状态：修正（冗余问题范围 0.00–9.08，不是 0.16–1.18；IwE=Instructions with Errors，IBTC=Instructions Beyond Tool Capabilities；干净指令并非零代价）。
- [R22] Zhang et al., Ask-before-Plan: Proactive Language Agents for Real-World Planning。locator：arXiv:2406.12639；https://arxiv.org/abs/2406.12639。状态：修正（97.3/92.9 与 47.0/16.9 是 Clarification Accuracy micro/macro，不是两类 blocker 识别率）。
- [R23] Mu et al., ClarifyGPT: Empowering LLM-based Code Generation with Intention Clarification。locator：arXiv:2310.10996；https://arxiv.org/abs/2310.10996。状态：已核实。
- [R24] Mozannar, Sontag, Consistent Estimators for Learning to Defer to an Expert。locator：ICML 2020；arXiv:2006.01862；https://arxiv.org/abs/2006.01862。状态：已核实（摘要级；未核对全文实验表数值）。
- [R25] Greenblatt, Shlegeris, Sachan, Roger, AI Control: Improving Safety Despite Intentional Subversion。locator：arXiv:2312.06942；ICML 2024, PMLR 235:16295-16336；main results Table 7。状态：修正（5%/10%/20%/50% 是 deferral 阈值，不是审计预算；2% 是模型输出审计预算，不是用户注意力预算）。
- [R26] Starmer et al. / I-PASS Study Group, Changes in Medical Errors after Implementation of a Handoff Program。locator：NEJM 2014;371(19):1803-1812；DOI 10.1056/NEJMsa1405556；EurekAlert 628556。状态：已核实（效应量为临床场景，不外推到编码任务）。
- [R27] Bowman et al., Measuring Progress on Scalable Oversight for Large Language Models。locator：arXiv:2211.03540；https://arxiv.org/abs/2211.03540。状态：已核实。
- [R28] Bansal et al., Does the Whole Exceed its Parts? The Effect of AI Explanations on Complementary Team Performance。locator：CHI 2021；arXiv:2006.14779；https://arxiv.org/abs/2006.14779。状态：已核实。
- [R29] Endsley, Kiris, The Out-of-the-Loop Performance Problem and Level of Control in Automation。locator：Human Factors 1995;37(2):381-394；DOI 10.1518/001872095779064555。状态：修正（实验是 navigation task；航空/过程控制是背景，不是实验场景）。
- [R30] Hadfield-Menell, Dragan, Abbeel, Russell, The Off-Switch Game。locator：arXiv:1611.08219；https://arxiv.org/abs/1611.08219。状态：已核实。
- [R31] Garcia-Molina, Salem, Sagas。locator：SIGMOD '87, pp. 249-259；DOI 10.1145/38713.38742。状态：已核实。
- [R32] Gray, Cheriton, Leases: an efficient fault-tolerant mechanism for distributed file cache consistency。locator：SOSP '89, pp. 202-210；DOI 10.1145/74850.74870。状态：已核实。
- [R33] Lu et al., Proactive Agent: Shifting LLM Agents from Reactive Responses to Active Assistance。locator：arXiv:2410.12361；https://arxiv.org/abs/2410.12361。状态：修正（精确率 49.78%，约一半不被接受；F1 66.47% 不是错误率）。
- [R34] Anthropic, How we built Claude Code auto mode: a safer way to skip permissions。locator：https://www.anthropic.com/engineering/claude-code-auto-mode。状态：已核实。
- [R35] yage.ai 对 Claude Code auto-mode 用户数据的转述。locator：https://yage.ai/share/claude-auto-mode-approval-illusion-20260808.html；官方一手：https://claude.com/blog/auto-mode-default-in-claude-code。状态：修正（97%/39%/13.6%/89% 与官方博文一致；“与 93% 冲突、无一手指出处”的说法错误）。
- [R36] Shaw, Nave, Thinking—Fast, Slow, and Artificial: How AI is Reshaping Human Reasoning and the Rise of Cognitive Surrender。locator：https://www.rivista.ai/wp-content/uploads/2026/04/1775540922849.pdf。状态：已核实。
- [R37] Trinh et al., HiL-Bench (Human-in-Loop Benchmark): Do Agents Know When to Ask for Help? locator：https://arxiv.org/abs/2604.09408。状态：已核实。
- [R38] Zhang et al., Don't Guess, Ask Wisely: Benchmarking and Training Proactive Elicitation in Open-Domain LLM Conversations。locator：https://aclanthology.org/2026.emnlp-main.1370/。状态：已核实。
- [R39] Zou, Kanoulas, Liu, An Empirical Study of Clarifying Question-Based Systems。locator：https://arxiv.org/abs/2008.00279。状态：已核实。
- [R40] Mark, Gonzalez, Harris, No Task Left Behind? Examining the Nature of Fragmented Work。locator：https://doi.org/10.1145/1054972.1055017。状态：已核实。
- [R41] Nanji et al., Overrides of medication-related clinical decision support alerts in outpatients。locator：https://psnet.ahrq.gov/issue/overrides-medication-related-clinical-decision-support-alerts-outpatients；JAMIA 2014;21(3):487-491。状态：已核实（88.2% 极严重 DDI 覆盖来自另一项原始研究）。
- [R42] Cemri et al., Why Do Multi-Agent LLM Systems Fail? locator：https://arxiv.org/abs/2503.13657（v2, 2025-04-22；v3 已改样本量与数值）。状态：修正（引用 v2 的 200+ 轨迹与 11.65% 等数字；v3 数值不同）。
- [R43] Kim, Gu, Park et al., Towards a Science of Scaling Agent Systems。locator：https://arxiv.org/abs/2512.08296。状态：已核实。
- [R44] Zheng, Hou, Yang, Zhang, Huang, Semantic Context Handoff with On-Demand Evidence for Long-Horizon Agents。locator：https://arxiv.org/abs/2611.24357。状态：修正（43%/41% 来自另一组 complete-system 对比；受控实验的 Pass@1 是 80.0%→86.9%）。
- [R45] Lindenbauer, Slinko, Felder, Bogomolov, Zharov, The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management。locator：https://arxiv.org/abs/2508.21433。状态：已核实。
- [R46] Satish, Sinha, Kawada, Yadwadkar, Beyond Token Savings: A Systematic Study of Context Compression in LLM Agents。locator：https://arxiv.org/abs/2609.32961。状态：已核实。
- [R47] Huang et al., Large Language Models Cannot Self-Correct Reasoning Yet。locator：https://arxiv.org/abs/2310.01798。状态：已核实。
- [R48] Replit, Doubling down on our commitment to secure vibe coding。locator：https://replit.com/blog/doubling-down-on-our-commitment-to-secure-vibe-coding。状态：修正（Agent 删除的是应用数据库中的数据，不是整库；费用 $607.70，不是 $4,500；删库与 code freeze 的时间关系有冲突）。
- [R49] Johnson, Goldstein, Do Defaults Save Lives? locator：Science 302:1338-1339 (2003)；DOI 10.1126/science.1091721。状态：已核实（42/82/79 是假设性在线实验的自报意愿）。
- [R50] Wang et al., Large Language Models are not Fair Evaluators。locator：https://arxiv.org/abs/2305.17926。状态：已核实。
- [R51] Fitz, Kushlev, Jagannathan, Lewis, Paliwal, Ariely, Batching smartphone notifications can improve well-being。locator：Computers in Human Behavior 101 (2019) 84-94；DOI 10.1016/j.chb.2019.07.016。状态：修正（n=237、每天 3 次、压力下降可确认；“两周/注意力缺陷症状/焦虑无显著改善/2022 元分析”无原文支持，见附录 A4）。
- [R52] Eze, Human-in-the-loop Isn't a Checkbox: Designing Meaningful Intervention in Automated AI Decisions。locator：SSRN 2026-04-20；DOI 10.2139/ssrn.6552159。状态：修正（二手副标题“Rubber-Stamp Risk in AI Oversight”不是原文；本文只用摘要确认的控制类型与指标）。
- [R53] Gao, Muñoz Barón, Habiba, Graziotin, Wagner, Evaluating the Impact of Explainable AI on Trust in AI-Assisted Code Review。locator：arXiv:2607.24601；ISSTA 2026 / PACMSE。状态：已核实。
- [R54] Kiana approval broker 的超时与取消语义。locator：`crates/kiana-session/src/approval_broker.rs:34, :451, :478, :500-526`；`crates/kiana-session/src/agent_session/approval.rs:318, :394-408`；`crates/kiana-session/src/agent_session/startup_recovery.rs:299-301`。状态：已核实。
- [R55] Kiana 后台任务终态通知。locator：`crates/kiana-session/src/background/journal.rs:182-190, :560-583`；`background/mod.rs:1020`；`agent_session/startup_recovery.rs:203`。状态：已核实。
- [R56] Kiana Work 域/上下文/审批规格与代码。locator：`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`；`docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md`；`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md`；`docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md`；`crates/kiana-session/src/work_context.rs`；`crates/kiana-session/src/subagent/work_store.rs:898-918`。状态：已核实。
- [R57] Kiana UI/计划现状。locator：`crates/kiana-interactive/src/render_core/modal.rs:103, :122, :208-226`；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs:38-43`；`crates/kiana-config/src/settings/schema.rs:850-852`；`/tmp/kplan/plan/WP09-plan-todo-ask.md:27, :46, :104-110, :154-160`。状态：已核实（计划审批与 AskUserQuestion 接线仍是 WP09 提案，不是已实现代码）。
- [R58] Kiana durable `kiana.inbox` 是用户输入提交队列，不是注意力收件箱。locator：`crates/kiana-durable/src/harness/inbox.rs:1-21, :218-227, :464-465`。状态：已核实。
- [R59] 用户设计想法与对话记录。locator：`Kiana_Work_设计想法总览.md`（全文）；`Kiana_Work_对话记录.md`（Clarify/Handoff State 段落）。状态：已核实（本地文档）。

### 附录：未核实材料（仅存档，不支撑任何决策）

- **A1 驾驶接管请求综述的数字**：Hanwen Deng et al., “How to design driver takeover request in real-world scenarios: A systematic review”, Transportation Research Part F 104 (2024) 411-432, DOI 10.1016/j.trf.2024.06.012。原文是 systematic review；48 篇/51 个实验、5–9 秒预算、速度与质量效应不显著等数字无法核对，故只作为“接管需要提前量”的背景，不进入决策依据。
- **A2 Apple “The system may delay the delivery of passive notifications”**：该句在所引 UNNotificationInterruptionLevel 页面无原文；官方只写 passive “adds to the notification list”。本文不据此论证批处理，只使用四档枚举。
- **A3 橡皮图章论文的“解释把自动化偏差从模型输出转移到模型理由”**：摘要与可核对内容不含该因果主张，不能作为设计依据；本文只用其“human review 可能不实质影响结果”与指标名称。
- **A4 通知批处理的“两周/注意力缺陷/焦虑/2022 元分析”**：摘要只确认 n=237、每天 3 次、压力下降；其余细节未核实，不能用于静默时段的效果承诺。
- **A5 Linear stop 回执时限**：文档只要求发最终 response/error，没有时限；“无时限”是未述而非明文。
- **A6 “打断后 23 分钟恢复”**：不是 Mark 2008 的结论（该实验约 20 分钟），原始出处未核实，本文不使用。
- **A7 Jules 自动批准计划的具体计时长度**：官方文档只写 “set on a timer”，未公开时长。
- **A8 跨 Work 打断预算的“每天 3–5 条”从业者建议**：未找到实证来源，本文不使用，改以自定负荷单位并由评测校准。
