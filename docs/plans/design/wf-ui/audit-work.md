# 旧计划审计：WP24 / WP12 对照 Work 新设计

> 审计日期：2026-11-27。
> 对象：`/tmp/kplan/plan/WP24-work-productization.md`（370 行）、`/tmp/kplan/plan/WP12-work-multiagent.md`（384 行）。
> 标尺：`/tmp/kplan/work-design/00-OVERVIEW.md` 的四组权威拆分与 INV-01..INV-22，以及模块 03（前台/焦点/收件箱）、04（注意力）、05（PM）、15（回执/证据）、16（验收门）、19（审批中心）；并按需对照 07/08/09/12/17/21/27/28。
> 总评：两份旧计划都是**工程验收清单**，不是产品交互设计。它们把 Work 当成"子 agent run 树 + accept/reject 按钮"，把"有没有审批 UI"当成交互问题的全部。工程纪律（只读、退出码、原子写、稳定字节、fail-closed）值得保留；对象模型、信息架构与交互面需要按新设计整体替换，而不是在旧 AC 上打补丁。

---

## 1. 旧计划的结构与每个 WP/AC 一句话概述

### 1.1 WP24 Work 产品化

标题：**WP24 Work 产品化：/work 面板、kiana work CLI、验收门与审计导出、worktree/CoW 隔离、企业托管配置、CI 门禁示例**。

六个目标：

1. 把 TUI 裸 `/work` 从一段文本升级为**只读**交互面板（列表、上下选择、回车详情、`r` 刷新、`Esc` 返回），空/加载/错误态齐全；既有文本子命令与 headless/RPC 行为不变。
2. 新增只读 `kiana work list/show/check/audit` CLI，`--session/--all/--json`，退出码 0-6，离线读账本不建目录、不抢 owner lease。
3. 离线验收门：文件族可查、`tests_passed:` 如实标 unverifiable、证据门 fail-closed；`--ci` 单行 JSON；确定性审计包 + sha256 信封 + Python 校验脚本 + CI 示例。
4. worktree 隔离：`kiana --worktree[=<name>]`，命名分支 `kiana-worktree-<slug>`，脏工作区携带（不落 stash）、信任继承 origin、`--resume` × `--worktree` 拒绝，`kiana worktree list/remove/sweep`。
5. 企业托管配置：`managed-settings.d/*.json` drop-in（base 先、字典序、后写覆盖）与 macOS plist / Windows 注册表 MDM first-source-wins，来源与错误进 `kiana doctor`。
6. CI 门禁示例与操作文档。

明确不做：不加新审批交互（审批归 WP12）、不加 `work.list/show/audit` RPC（桌面/控制面归 WP21/22）、不改持久化格式（`kiana.work_records` v1 一字节不改）、不重跑 `tests_passed`、不做联网验收、不做 Linux MDM、不升级依赖、不改 LocalSet。

现状事实（计划自述）：`WorkRecord` v1、`WorkLifecycle = Submitted/Accepted`、`WorkState = Running/Terminal`、`WorkResult`（session_file/review_gate）、`/work` 已是文本子命令、`/tasks` 面板是模板、RPC 仅 `work.approvals/approve/deny/verify/accept/reject`、CLI help 是冻结 golden。

验收条件（保留编号，每条一句）：

- **WP24-AC01** `work list --json` 基线：schemaVersion 1、createdAtMs/workId 升序、无绝对路径。
- **WP24-AC02** 过滤、human 输出与空列表。
- **WP24-AC03** `work show` 正常输出与未找到 exit 4。
- **WP24-AC04** 活会话保护：另一进程持有 owner lease 时 exit 3，不并发接管。
- **WP24-AC05** 未知会话无副作用（不建目录、不写文件）。
- **WP24-AC06** `--all`、legacy 与损坏数据跳过并可诊断。
- **WP24-AC07** 裸 `/work` 列表面板 + 详情，兼容旧文本与 headless。
- **WP24-AC08** 面板只读：任何按键不写账本/会话。
- **WP24-AC09** 空态/加载态/错误态齐全。
- **WP24-AC10** 刷新代际 guard + `CancellationToken`。
- **WP24-AC11** 离线验收文件族：pass/fail/unchecked。
- **WP24-AC12** `tests_passed:` 恒 unverifiable；空条件与未知 workdir 判不可判定（exit 2）。
- **WP24-AC13** 证据门 fail-closed。
- **WP24-AC14** `--ci` 恰好一行 JSON。
- **WP24-AC15** 审计包确定性与 sha256 信封。
- **WP24-AC16** 审计包内容完整性（runs/approvals/verification/userAcceptance/isolation）。
- **WP24-AC17** 审计包原子写、拒绝覆盖、0o600。
- **WP24-AC18** 转录扫描有界、只读、上限 8 MiB。
- **WP24-AC19** TUI/CLI 审计包跨入口一致。
- **WP24-AC20** `worktree create` 与 `--worktree` 基本路径。
- **WP24-AC21** slug/校验/帮助 golden。
- **WP24-AC22** 脏工作区携带且不落 stash。
- **WP24-AC23** 信任继承 origin。
- **WP24-AC24** `--resume` × `--worktree` 明确拒绝。
- **WP24-AC25** `worktree list/remove` 与 dirty 保护。
- **WP24-AC26** 孤儿清扫 fail-closed。
- **WP24-AC27** managed drop-in 枚举与合并顺序。
- **WP24-AC28** 非法 drop-in 不阻断启动。
- **WP24-AC29** 优先级/策略/兼容测试。
- **WP24-AC30** macOS MDM 读取。
- **WP24-AC31** Windows 注册表 MDM 读取。
- **WP24-AC32** Linux 无 MDM 的明确行为。
- **WP24-AC33** 审计校验 Python 脚本（纯标准库）。
- **WP24-AC34** CI 示例 workflow（固定 SHA、只读权限）。
- **WP24-AC35** 权限拒绝失败路径。
- **WP24-AC36** MDM 探测超时。
- **WP24-AC37** kill -9 恢复与陈旧租约。
- **WP24-AC38** 旧数据只读与 sidecar 可选。

切片：**S1** 只读 CLI 骨架 → **S2** `/work` 交互面板 → **S3** 离线验收与 `--ci` → **S4** 审计导出 → **S5** worktree 创建/携带/信任 → **S6** worktree 生命周期与清扫 → **S7** 托管 drop-ins → **S8** 企业 MDM → **S9** CI 校验器/示例/文档。

开放问题 1-11：MDM 产品标识；`work list` 缺省会话；离线 `check` 的 workdir；worktree 根；macOS managed 目录；Windows HKCU 语义；审计包内容边界；exit 2 与 auth `invalid_state` 冲突；worktree 保留策略；`/work` 面板是否长期只读；是否把 `work.list/show/audit` 纳入协议。

### 1.2 WP12 Work/多代理默认可用

六个目标：

1. `task` 工具在新会话默认激活，可用 `--exclude-tools task`/`defaultTools` 退出；后台能力不可用时给启动诊断。
2. TUI Work 审批卡：带 Work 上下文与选项、`approve_work`/`deny_work` 回填、决定后留收据、过期/拒绝/取消都有终态。
3. 子代理 `WorkEvent` 从生产侧接入会话事件流（`WorkEventSink` 不再只有测试在用），TUI/RPC/print 可观察。
4. 子代理控制面：`task_send`（steer/follow_up）、`task_wait`、`task_interrupt`（取消 + 清挂起审批）、`task_resume`（复用 `resume_work`），与 `task` 同族激活，子代理工具池过滤整族。
5. agent frontmatter 全字段：`model/effort/mcpServers/hooks/skills/memory/background/description/prompt` 补齐语义。
6. `--agents <json|@file>` 与 `/agents` 面板；项目 `.kiana/agents` 信任门禁，未信任显示"未加载"。

明确不做：agent 编辑器/向导；"永久允许/本会话总是允许"持久化；`/work` 完整面板；嵌套委派；远程/云端子代理；每 agent 独立 MCP；插件 agent 目录；`--agent <file>` 主线程切换；逐工具内联进度；`WorkEvent` 落盘（只内存投影）；FirstTimeSetup 向导。

验收条件（保留编号，每条一句）：

- **WP12-AC01** 新会话默认激活 `task`。
- **WP12-AC02** opt-out 三条路径都生效。
- **WP12-AC03** 无 delegator 时不暴露 `task`。
- **WP12-AC04** 默认激活但后台不可用 → 启动诊断。
- **WP12-AC05** 旧会话恢复兼容。
- **WP12-AC06** `--agents` 内联 JSON 与 `@file`。
- **WP12-AC07** `--agents` 优先级与跨 `/new` 存活。
- **WP12-AC08** `--agents` 结构校验与错误信息。
- **WP12-AC09** 项目 agent 目录信任门禁。
- **WP12-AC10** 会话级定义目录缓存/刷新/来源视图。
- **WP12-AC11** 审批 transport 能力位决定 Interactive/Headless。
- **WP12-AC12** 批准后 Run 继续、工具执行。
- **WP12-AC13** 拒绝 → Work failed、不执行、留收据。
- **WP12-AC14** TTL 过期与迟到决定幂等。
- **WP12-AC15** 多挂起审批 FIFO 与焦点。
- **WP12-AC16** 危险工具默认聚焦"拒绝"。
- **WP12-AC17** WorkEvent 生产投影序列、单调、非落盘。
- **WP12-AC18** RPC/print 线协议字节稳定。
- **WP12-AC19** Sink 生命周期安全。
- **WP12-AC20** `task_send` steer/follow_up。
- **WP12-AC21** `task_send` 错误面。
- **WP12-AC22** `task_wait` 成功/超时/未找到/边界。
- **WP12-AC23** `task_interrupt` 取消 + 清挂起审批。
- **WP12-AC24** `task_resume` 拒绝/成功路径。
- **WP12-AC25** 控制工具与 `task` 同族激活。
- **WP12-AC26** frontmatter `model/effort`。
- **WP12-AC27** `mcpServers` Reference 过滤、Inline 拒绝。
- **WP12-AC28** hooks/skills/omitClaudeMd/未知字段。
- **WP12-AC29** memory user/project/local。
- **WP12-AC30** background 三态。
- **WP12-AC31** `/agents` 面板（TUI + headless）。
- **WP12-AC32** 兼容/崩溃恢复/全量收口。
- **WP12-AC33** 子代理工具池不含控制面工具族（防越级）。

切片：**S1** 目录 → **S2** `--agents` → **S3** `task` 默认激活 → **S4** 审批 transport + `abandon_pending` → **S5** TUI 审批卡与收据 → **S6** WorkEventSink 生产投影 → **S7** 控制面 send/interrupt/registry → **S8** wait/resume/watch → **S9** frontmatter 全字段 → **S10** `/agents` 面板与收口。

开放问题 1-12：`task` 默认 vs 首启询问；控制工具命名；本会话总是允许；agents settings 归属；`--agent <file>`；后台 resume 语义；`work_event` 命名；effort tokens；审批 TTL；RPC 是否暴露 `agents.*`；last run 数据源；hooks 作用域。

---

## 2. 基于旧 Work 模型的地方 → 应替换为哪个新对象/决策

1. **WorkGraph 子 agent run 树** → 07 的 DispatchContract + 08 的 Worker child run，Sub-PM 是 depth-1 child **Work**（INV-07），UI 应呈现 **dispatch 树 + 每个 child 的回执/验收状态**，不是图节点。旧计划从未定义 dispatch 合同、目标/边界/回执要求，只按 run 树展示。
2. **`WorkRecord` v1 的 `Submitted/Accepted` 生命周期** → Work ledger v3 header（`work_uid` 唯一权威、journal、outbox）；`Accepted` 不再是生命周期状态，而是 16 的验收事实（按 `submission_seq`）。Work 生命周期应为 Active/Paused/Closed/Abandoned，验收可多次、可被 superseded。
3. **`WorkState = Running/Terminal`** → Run 状态机（07/08）与 20 的恢复语义；"终态"不等于"验收通过"，"终端"也不能把迟到结果直接盖掉（INV-22）。
4. **`WorkResult`（session_file/review_gate/evidence sha256）** → 15 的 `Receipt{conclusion, claims, unknowns, blockers, next_steps, consumption, limitations}` + `EvidenceManifest/Locator/Selector/Resolution` + `FactStatus`。旧 `WorkResult` 只有一个结果文件与哈希，无法表达"结论 + 证据定位 + 适用版本 + 未知项"。
5. **accept/reject 二态按钮** → 16 的 `Verdict{Passed,Failed,Unverified}`、`GateOutcome{Accept,Reject,StaySubmitted,Superseded,NeedsManualReconciliation}`、`AcceptanceDecision`（含 `historical`）、`ReasonCode`、`Decider`。用户覆盖必须单独记录为 `UserAcceptedUnverified`，不得改写原裁决；UI 必须显示三态而非二态。
6. **离线 `file:` / `tests_passed:` 验收条件** → 16 的 `AcceptanceKey{work_uid, run_id, submission_seq, epoch, criteria_version/hash, base/head, artifact_digest, test_source_hash, env, runner_id, verifier_id, policy_version, hash_scheme}` 与受保护测试、test provenance、`SUITE_RAN`、独立性分级。旧 `kiana work check` 最多是**诊断消费端**，不能自称验收门。
7. **`WorkApproval::Headless/Interactive` 二枚举** → 19 的 PermissionEngine（工具执行前）与 Approval Center（人的决定）分层；transport 能力位只决定**展示通道**（TUI/RPC/桌面/通知），不再是审批模型本体。`ApprovalRequest/Binding/Display/Token` 绑定 `tool/requested_args_digest/executed_args_digest/resource_scope_digest/policy_hash/profile_hash/principal`，执行前重校验。
8. **`ApprovalBroker` 统一 TTL 600000** → 04 的 `AttentionRequest`（`kind/class/phase/blocking/slots/options/default_option/evidence_refs/on_silence/deadline_ms/budget_units`）与 `on_silence = declined|timed_out|no_responder|expired`；静默绝不直接写 Failed。19 的审批 TTL 只是其中一类；审批与"缺信息/目标冲突/验收标准缺失"必须同层可见。
9. **"WorkEvent 只内存投影、不落盘"** → 21 journal / 04 InboxItem / 27 outbox / 审计包所需的 **durable domain events**（snapshot + delta、单调 seq、ack watermark）。旧 AC17 明确"非落盘"，与 INV-11 注意力分层、审计确定性、断线恢复直接冲突。
10. **`task_send/task_wait/task_interrupt/task_resume` 控制面工具** → 05 PM 的封闭动作集：`dispatch/cancel/request_revalidation/submit_for_acceptance/replan/stop_with_gaps/escalate` + 唯一的 `evidence.read`。用户对子 agent 的控制走 03 的显式命令与 04 的接管（stop/pause/cancel/deny/expire），不应把控制面暴露成子 agent 可调工具族；"防越级"应从"过滤工具名"升级为"PM 动作集封闭 + PI-1..PI-8"。
11. **`resume_work` 重跑旧 run** → 20 的恢复策略：副作用四级、未知不重放；08 child run 恢复需幂等键与执行租约。旧 AC24 只测"拒绝/成功"，没有"未知状态如何 reconcile"。
12. **`ModalArbiter` 审批卡** → 03 的单值焦点 + `FocusMarkerV2/FocusResolution`（Applied/Required/RepairRequired/None）与 04 的统一注意力卡（1-3 问、2-5 选项、自由文本恒可用、控制字符清洗）；审批卡只是注意力卡的一种 `kind`。
13. **focus marker `{"workId":"<decimal>"}`** → 03 `FocusMarkerV2{work_uid, work_id, owner_conversation_id, origin, seq, at_ms, policy_version}`；`work_id` 是会话内别名，跨端/跨会话必须靠 `work_uid`，且需要 `RepairRequired{reason, observed}` 修复态。
14. **`has_interactive_ui` 过宽判断** → 19/04 的显式能力协商（如 app-server `InitializeCapabilities` 的 `humanCommand` 审批与 pending replay），UI 能力不是布尔环境探测。
15. **"本 WP 不加 RPC"** → 21 的 protocol v3（桌面端、多端快照/增量、焦点单写者租约、ack watermark）。WP24 OQ10/OQ11 已预感"面板是否长期只读、是否纳入协议"，但没有拍板；新设计必须一次性定义协议面。
16. **退出码 0-6 与 auth `invalid_state` 共用 exit 2** → 需要独立退出码表/命名空间（WP24 OQ8 自认冲突）。CLI 契约应区分"不可判定""未授权""数据损坏""会话占用"。
17. **"不做嵌套委派" + "子代理工具池过滤"** → 07 的 Sub-PM 一层 child Work（允许一层、禁止二层）+ 09 的 AgentProfileSpec（工具面/模型/预算/权限的组合），而不是永久禁止或仅删工具名。
18. **"审批后 Work failed 留收据"** → 05 的 dispatch 回执两维 `status × stop_reason` + 15 ReceiptVerdict/EvidenceVerdict；失败也有完整回执与证据，不得只有一句终态。
19. **`/work` 面板的列表/详情二元结构** → 03 的 `ForegroundSnapshot{watermark_seq, focus, candidates, inbox_counts, work_views}` + `ReturnView{work, objective, acceptance, last_decision, unseen_receipts, stale_facts}` + `InboxItem{Receipt|Failure|NeedsUser|Approval}`；列表不是产品首页，"回到现场"才是。
20. **`work.accept/reject` RPC 语义** → 16 的 submit-for-acceptance 与 gate decision 分离：提交 ≠ 验收（00-OVERVIEW）；用户端动作是"提交验收/覆盖为 Unverified/要求重新验证"，而不是 accept/reject 一个 Work。

---

## 3. 交互设计弱点

### 3.1 信息架构

- WP24 `/work` 只有"列表 + 详情 + 刷新 + Esc"，WP12 只有"审批卡 + 收据文本"。整套新设计中的 **PM 决策流（dispatch/replan/stop_with_gaps/escalate）**、**回执**、**事实陈旧（Current/Historical/Unknown）**、**验收三态**、**收件箱/ReturnView**、**交接包**、**预算**、**记忆候选审批**、**Sub-PM 树**、**CompileReport/降级 Scope** 没有任何呈现位。
- 没有"焦点栏/现场恢复"概念：用户离开再回来，旧计划只能重新列 Work；无法回答"我上次看到哪、哪些回执未读、哪些事实已过期"。
- 没有信息分层（03 的 Lane：UserInput=0/Foreground=1/Background=2）；后台/迟到结果、失败、NeedsUser、Approval 混在同一列表或事件流里，无法按注意力优先级排序。
- 没有"未知/不确定"的一等展示：未知项、Unverified、Unknown fact、OutcomeUnknown 审批、CompileReport 缺失都被压成普通文本或成功态。

### 3.2 空态/错误态/断线态

- 只有 AC09 的"空/加载/错误"三态；没有 **断线/重连/快照陈旧/离线只读/降级确认**。03 D8/D9 要求快照 + 增量、离线只读、失败可见可修复；旧计划没有 stale watermark、没有 `RepairRequired` 修复卡、没有"错误 ≠ 空"的区分。
- WP24 AC09 的空态大概率是"没有 Work"一句话，而不是可行动的空态（新建 Work/查看示例/检查后台能力）。
- 没有"数据损坏但可继续"的交互：AC06 只要求跳过，用户看不到哪些被跳过、为什么、如何修复。
- 没有服务端/守护进程不可达时的恢复页或重试策略；桌面端从零开始也没有 bootstrap/恢复态设计。

### 3.3 窄终端/小窗口

- 旧计划只有 80x24 与 120x30 的 golden 快照；没有 **resize 矩阵**（40/60/80/100/160 列，行高变化），没有窄终端下降级布局（单列、折叠字段、横向滚动），没有 CJK 双宽字符对齐测试。
- 审批卡/详情页/审计摘要没有最小宽度与换行策略；长 `ApprovalDisplay.action_lines`、长证据路径、长 diff 在窄终端会截断或撑破边框。
- 桌面端没有任何窗口最小尺寸、分栏折叠、窄窗口单栏化、缩放/高 DPI 设计。

### 3.4 键位冲突

- WP12 的 `a/d/y/n/Enter/r` 与 WP24 的 `r/Esc/↑↓` 是硬编码散落在各组件，没有 **keymap 注册表**、没有上下文（modal scope）、没有冲突检测、没有用户自定义/持久化。
- 没有为长 payload 提供全屏逃生口（审批参数、diff、证据、审计包），也没有"跳到底部"的键盘路径；长 transcript 中一旦离开底部很难回到底部。
- 审批卡与编辑器/补全/面板共用按键时没有优先级说明；`Esc` 在不同层级（取消流式、关闭面板、返回列表）语义冲突没有矩阵。
- 没有键位帮助/可发现性（`?`/命令面板），也没有"哪些键当前可用"的状态提示。

### 3.5 可达性

- 没有屏幕阅读器路径：TUI 无 `aria-live` 等价物（终端下至少要有"新消息不轰炸、关键状态单独播报"的策略），桌面端没有 live region/role 设计。
- 状态几乎只靠颜色（绿/红/黄）区分；没有色盲主题（deuteranopia/protanopia）、没有高对比/forced-colors、没有 no-color/ANSI16 降级验收。
- 没有焦点顺序、focus ring、键盘可达性测试；审批"默认聚焦拒绝"是好的，但没有说明焦点可见性与读屏朗读内容。
- 图标/边框/emoji 作为唯一语义载体；没有文本等价物。

### 3.6 国际化

- 错误消息、收据模板、面板标题、空态文案、审计摘要都是硬编码英文；没有 locale 目录、没有复数/日期/数字/相对时间格式化、没有 bidi 隔离、没有 RTL 布局。
- CJK 宽度、换行、截断、对齐没有测试；中文用户看到的对齐/列宽会坏。
- 退出码/CLI 错误与 TUI 文案没有共享词表，跨入口措辞不一致。

### 3.7 性能（长 transcript、大 diff）

- 没有 transcript 虚拟化、窗口化渲染、事件合并/背压、分页/懒加载；长会话（数万条）会全量重建，流式输出每个 token 触发重排。
- 大 diff、长工具输出、审计包、证据 manifest 没有阈值/折叠/分页/虚拟化策略；AC18 只限制"扫描 8 MiB"，没有限制**渲染**成本。
- 没有性能预算（首屏时间、滚动帧率、内存上限、事件处理延迟）与基准测试。
- 刷新是全量重建而非增量；没有代际 guard 之外的脏区/批处理设计。

### 3.8 多端一致性

- 没有 `ForegroundSnapshot/Delta`、watermark、事件 seq、ack watermark；TUI/RPC/桌面各自解释事件，无法保证同一视图。
- 没有焦点单写者/租约；多端同时操作会互相覆盖，旧计划只有"活会话保护 exit 3"这一条 CLI 级保护。
- TUI 与未来的桌面端没有共享的视图模型/文案/键位语义；WP24 明确"不加 RPC"，桌面端只能另起炉灶。
- 没有 view pin/epoch：重连后不知道当前视图对应哪个 policy/profile/seq，可能把旧快照当新状态。

### 3.9 离线/重连

- 没有 cursor/ack 的断点续传；断线期间的事件、回执、审批过期无法补齐。
- 没有重放/去重/幂等展示（`dedup_key`）、没有 fencing epoch 处理、没有接管（三级）UI。
- 没有离线只读模式与"本地已过期"提示；没有"服务恢复后自动刷新并标出差异"的机制。
- WP24 AC37 只覆盖 worktree 场景的 kill -9 恢复，不覆盖会话/审批/派工的中断恢复。

### 3.10 测试方法缺失

- 只有 golden 文本快照与单元测试；没有 **PTY 端到端**（真实按键、resize、粘贴、括号粘贴、鼠标）、没有屏幕阅读器/键盘遍历测试、没有 i18n 伪本地化测试、没有性能基准。
- 没有断线/重连/慢消费者/事件乱序/重复投递的测试；没有多端并发/租约抢占测试。
- 没有桌面端 e2e（窗口生命周期、sidecar 崩溃重启、bootstrap 恢复、权限/安全边界）。
- 03 明确要求真实 TUI/RPC 入口冒烟（T1-T10），旧计划没有对应验收；WP12 的"fake provider/TestBackend"是好起点，但只覆盖模型侧，不覆盖交互侧。

---

## 4. 本地参考项目里更好的做法（均实际打开）

### 4.1 审批与注意力

- `reference_project/codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs:186-197`：`ApprovalOverlay` 持有 `current_request` 与 `queue: Vec<ApprovalRequest>`，多审批排队而不是只显示一个。
- 同文件 `:223-242`：`enqueue` / `dismiss_resolved_request`，决定后从队列移除并点亮下一个。
- 同文件 `:329-341`：选项同时显示 shortcut 与 `open_fullscreen` 提示，为长 payload 提供全屏逃生口。
- 同文件 `:417-426`：用户决定后 `InsertHistoryCell(new_approval_decision_cell(...))`，把"谁在何时决定了什么"落回时间线，而不是弹窗消失即无痕。
- 同文件 `:584-606`、`:618-621`：`KeymapContextSet(Approval).with(List)` 的上下文键位与 `ctrl-c` 取消。
- 同文件 `:646-648`：`terminal_title_requires_action() -> true`，用终端标题作为时间线外的注意力通道（对应 `action_required_title.rs:3` 的 `"[ ! ] Action Required"`）。
- `reference_project/codex/codex-rs/tui/src/keymap.rs:509-524`：`ApprovalKeymap` 把 `open_fullscreen/open_thread/approve/approve_for_session/approve_for_prefix/deny/decline/cancel` 全部做成可配置 `KeyBinding`，是键位注册表而非硬编码。
- `reference_project/goose/ui/desktop/src/components/ToolApprovalButtons.tsx:101-118`：stale approval 用 `staleApprovalRequest` 明确报错，而不是把旧请求当新请求执行。
- 同文件 `:120-137`：决定后显示 "allowed once/allowed/denied" 状态文本；`:146-149` 用 `role="alert"`。
- `reference_project/goose/ui/desktop/src/components/SubagentSessionNotice.tsx:27-31`：`role="status"` 明说 "Subagent progress isn't shown live here." 并提供 "Load latest progress" —— 诚实标注能力限制，不假装实时。

### 4.2 焦点、收件箱与错误/空态

- `reference_project/opencode/packages/app/src/home/sessions/view.tsx:285-325`：错误态 `role="alert"` 且带 retry；不可用态 `role="status"`，只在 offline 时给 retry。
- 同文件 `:1063-1089`：注释直接写 "The list could not load, or the server cannot answer. Never the empty state, which offers to create a session." —— **错误态绝不能渲染成空态**。
- 同文件 `:1033-1061`：空态包含解释与新建按钮，是可行动空态。
- `reference_project/opencode/packages/session-ui/src/sources/sources-panel.tsx:161-186`：证据来源面板用 `aria-expanded`、`disabled=!expandable`、错误文案与 `noResults`，并支持 reduced motion。

### 4.3 长会话与大 diff 性能

- `reference_project/ClaudeCode/src/hooks/useVirtualScroll.ts:10-55`：`DEFAULT_ESTIMATE=3`（故意低估）、`OVERSCAN_ROWS=80`、`COLD_START_COUNT=30`、`SCROLL_QUANTUM=40`（避免每个滚轮 tick 触发全 React commit）、`PESSIMISTIC_HEIGHT=1`、`MAX_MOUNTED_ITEMS=300`、`SLIDE_STEP=25`（限制单次 commit 的挂载成本）。
- `reference_project/ClaudeCode/src/components/VirtualMessageList.tsx:306-317`：message keys 用增量数组，流式只 push，避免 2.7 万条消息时每条消息 O(n) 重建。
- `reference_project/opencode/packages/session-ui/src/pierre/virtualizer.ts:17-25`：`virtualizeLineThreshold = 200`，视口两侧各 1000px overscan（约 100 行），超过 200 行才虚拟化；diff 行高 24。
- `reference_project/opencode/packages/session-ui/src/timeline-next/row.tsx:1202` 与 `.../timeline/session-timeline-row.tsx:1226`：消息内容 `aria-live="off"`，避免流式输出持续轰炸屏幕阅读器；`message-nav.tsx:36` 用 `role="list"`。

### 4.4 键位冲突、可达性与国际化

- `reference_project/opencode/packages/app/src/settings/keybinds/machine.ts:9,40,124-125`：录制快捷键时携带 `conflictTitles`，冲突产生 `notify.conflict`。
- `reference_project/opencode/packages/app/src/settings/keybinds/keybinds.tsx:318-345,377-380`：`conflicts()/conflictsFor()` 与冲突弹窗显示占用标题。
- `reference_project/opencode/packages/app/src/components-lab/focus-visibility.stories.tsx:105-145`：a11y 回归标本卡（name/failure/target/keys/sizing/source/fix），覆盖 "Narrow the browser and Tab to the Tabs button"、"ring cut at top/bottom"、aria-label 等真实失败。
- `reference_project/opencode/packages/app/src/components-lab/focus-rings.stories.tsx:70-100`："Jump to latest" 是长 timeline 唯一的键盘回底方式；loading 按钮保留 ring 并带 `aria-busy`。
- `reference_project/opencode/packages/app/src/home/sessions/view.css:1,79,98,104`：`max-width:767px` 响应式行布局、`forced-colors: active` 用 `Highlight/HighlightText`、`width>=48rem` 调整 `scroll-margin`、`focus-visible` 的 `outline-offset`。
- `reference_project/codex/codex-rs/tui/src/style.rs:75`：注释 "Yellow can disappear on light themes; use it only with a known dark background"；`:115-127` 说明 fallback 灰阶为 xterm 扩展色且对比度 8.4:1，ANSI16/Unknown 退回终端自身前景/背景；`:385-425` 有浅色终端、ANSI16、no-color 的单元测试。
- `reference_project/gemini-cli/packages/cli/src/ui/themes/theme-manager.ts:13-14`：内置 `GitHubDarkColorblind` 与 `GitHubLightColorblind` 主题，色盲不是口头承诺。
- `reference_project/opencode/packages/app/src/runtime/i18n/`：69 个 locale 文件；`desktop-native.test.ts:72-84` 用 `Intl.Locale/NumberFormat/DateTimeFormat/PluralRules/ListFormat/DisplayNames/Segmenter` 校验每个 locale；`ar.ts` 等含 `⁨/⁩` bidi 隔离符。

### 4.5 多端、重连与状态恢复

- `reference_project/ag-ui/spec/1.0/schema.json:381-416`：`StateSnapshotEvent` 整体替换状态用于 resync；`StateDeltaEvent` 是 RFC 6902 patch，且明确 well-formed 不保证 applies —— 需要快照兜底。
- 同文件 `:890-906`：`RunFinishedSuccessOutcome` 带 `pendingToolCallIds`；`:908-923` `RunFinishedInterruptOutcome` 暂停，恢复 = 新 run + answers（至少 1 个）；`:924-933` `cancelled` 若客户端不认识 outcome 会被剥离并读成 success，故在 1.0 前改名 —— 状态枚举前后向兼容的真实教训。
- `reference_project/ag-ui/integrations/claude-agent-sdk/NATIVE_CHILD_RECOVERY_VALIDATION.md:1-80`：恢复验证覆盖 two root calls 经 refresh 双方问题都存活、部分回答只保留另一个问题且不重跑 executor、root denial 经消息重传和再次重启仍不执行、two children 先子后父、nested child 从叶子向外修复、mixed root/native/frontend、follow-up question 恢复后继续问；并明确 "There are no paid inference calls"，验证的是调度/持久化/身份/模型可见内容。
- `reference_project/codex/codex-rs/app-server-protocol/src/protocol/v1.rs:29-50`：`InitializeParams/ClientInfo/InitializeCapabilities`，注释明确 `humanCommand` 审批需 `experimentalApi`，pending requests 可 replay 给兼容客户端。`v2/thread.rs:380` `ThreadResumeParams`、`v2/turn.rs:374` `TurnInterruptParams`。
- `reference_project/opencode/packages/app/src/runtime/server/health.ts:98-116`：健康检查 timeout/retryCount/retryDelay 线性退避，仅网络类错误可重试；`registry/controller.test.ts:8-28` 排序 healthy > unknown > checking > unreachable，注释 "A tunnel that just moved is still being checked, not failed." —— 未知不等于失败。
- `reference_project/ClaudeCode/src/utils/concurrentSessions.ts:1-70`：`SessionKind interactive/bg/daemon/daemon-worker`，pid 文件注册，`claude ps` 可见；bg 会话 exit 只 detach 客户端不杀进程。
- `reference_project/ClaudeCode/src/utils/messageQueueManager.ts:126-183`：输入队列 priority `'now'/'next'/'later'`，同级 FIFO，用户输入默认 `'later'`，是"打断/排队"的可用起点。

### 4.6 桌面端（Tauri 2）

- `reference_project/qwen-code/packages/desktop/src-tauri/src/runtime.rs:17-20`：`LISTEN_PREFIX`、`STARTUP_TIMEOUT 45s`、`HEALTH_RETRY_INTERVAL 100ms`、`HEALTH_REQUEST_TIMEOUT 2s`、`FAILURE_OUTPUT_LIMIT 16KiB`。
- 同文件 `:69-101`：sidecar 独立进程组、stdout/stderr 捕获、启动前共享 child，保证并发 stop 不孤儿化；`:121-123` stop 置 `stopping` 并杀组；`:143-157` `spawn_runtime_group`（Windows `CREATE_NO_WINDOW`，Unix group_spawn）；`:82` 随机 `QWEN_SERVER_TOKEN`。
- `reference_project/qwen-code/packages/desktop/src-tauri/src/main.rs:120-172`：single-instance 插件聚焦主窗；`ApplicationState{runtime,pending_runtime,settings,log_path,origin,last_error,last_workspace,window_dirty,start_generation,starting}`；命令白名单 `bootstrap_state/change_zoom/choose_workspace/open_logs/restart_runtime/install_update`。
- 同文件 `:743-755`：300ms 窗口状态脏标记 flusher；`:780-806` `navigate_to_bootstrap` 恢复页 + `require_bootstrap_origin` 只允许 bootstrap origin 调用；runtime 停止事件 → bootstrap 恢复页。
- `reference_project/qwen-code/packages/desktop/src-tauri/tauri.conf.json`：CSP `default-src 'self'`、object/base/form/frame 全 none、connect-src 仅 ipc；capabilities 仅 bootstrap/web-shell-external-url；single instance；updater 公钥/端点；bundle app/dmg/nsis/appimage/deb。
- `reference_project/qwen-code/packages/desktop/src-tauri/capabilities/bootstrap.json`：最小权限（event listen/unlisten、start-dragging、allow-bootstrap-state、change-zoom、choose-workspace、install-update、open-logs、restart-runtime）。

### 4.7 渲染测试与快照

- `reference_project/codex/codex-rs/tui/Cargo.toml:193`：insta 快照；`src/snapshots` 与 `bottom_pane/snapshots` 下大量 `.snap` 作为渲染 golden，可直接借鉴到 `kiana-tui` 的窄/宽终端矩阵。

---

## 5. 值得保留的部分

- **只读/无副作用纪律**：WP24 的 `/work` 面板与 CLI 只读、未知会话不建目录、审计导出只写用户显式指定路径。这应成为 30/31 的默认姿态：消费端永不隐式写。
- **退出码契约**：0-6 的思路可保留，但必须解决 AC12/OQ8 的 exit 2 与 auth `invalid_state` 冲突，并与协议错误码统一。
- **`kiana-json` 稳定字节**：所有 `--json`/golden/审计包必须走 `kiana-json`，跨入口一致；这是可测试、可 diff 的基础。
- **owner lease / 活会话保护**（AC04）与 **原子写/拒绝覆盖/0o600**（AC17）：多端单写者、审计包安全的直接前身。
- **legacy/损坏数据跳过且可诊断**（AC06）、**有界转录扫描**（AC18）、**跨入口一致 golden**（AC19）：可保留为数据层验收。
- **worktree 全套工程细节**：脏工作区携带不落 stash、信任继承 origin、`--resume` 拒绝、dirty 保护、孤儿清扫 fail-closed、kill -9/陈旧租约恢复（AC20-AC26、AC37）；与交互面正交，可直接沿用。
- **托管配置 drop-ins / MDM**（AC27-AC32、AC35-AC36）：虽然不属于 30/31 的交互面，但属于产品化底座，保留。
- **审批 transport 能力位**（WP12 AC11）：正确识别了"有没有 UI"是传输能力问题；只需升级为 19 的 Approval Center 能力协商，而不是模型枚举。
- **`abandon_pending_for_run`**（WP12 S4）：Run 终止时清理挂起审批，是 04/19 状态机的必要动作。
- **审批 id 绑定、FIFO、TTL 幂等、危险工具默认聚焦拒绝**（AC14-AC16）：与 19 的 `ApprovalToken` 单次消费/重校验方向一致，可作为 UX 层保留。
- **子代理工具池排除控制族**（AC33）：意图正确（防越级），但实现应升级为 05 的 PM 封闭动作集 + 07 的 Sub-PM 权限只减不增。
- **`--agents` 解析/@file/优先级/结构校验/信任门禁/会话级目录与来源视图**（AC06-AC10）：可映射到 09 AgentProfileSpec 的定义注入与信任模型。
- **agent frontmatter 全字段**（AC26-AC30）：`model/effort/mcpServers/hooks/skills/memory/background` 的语义补齐仍有价值，只是要放进 AgentProfileSpec 的统一 schema。
- **`/agents` 只读信息层级**（AC31）：先只读、再编辑，是正确的产品节奏。
- **fake provider / TestBackend / golden / AC 的 Given-When-Then / 不跑真实模型**：测试纪律应保留并扩展到 PTY、resize、a11y、i18n、重连与桌面 e2e。
- **"不做"清单本身**：WP12/WP24 明确写不做什么，避免范围蔓延；30/31 应继承这种写法，但"不做"的边界要按新设计重画（例如不再有"WorkEvent 不落盘"）。

---

## 6. 对 30/31 的直接结论

1. **30（TUI）**：以 03 的 `ForegroundSnapshot/Delta + FocusMarkerV2 + ReturnView + InboxItem` 为骨架，以 04 的 `AttentionRequest` 统一审批/提问/缺信息；`/work` 不是列表页，是"焦点 + 收件箱 + 现场恢复 + 证据/回执/验收三态"的工作台。必须定义窄终端矩阵、keymap 注册表、no-color/色盲/读屏、i18n、虚拟化与重连。
2. **31（Desktop）**：Tauri 2 + React，sidecar stdio JSONL；协议面直接按 21 protocol v3 的 snapshot/delta/watermark/lease 设计，禁止复用旧 `WorkGraph/accept/reject` 视图模型。桌面端应复用同一视图模型与文案，只替换渲染层。
3. **旧计划可以保留的是工程约束与安全纪律，不能保留的是对象模型与信息架构**；任何"在 WP24 面板上加几个字段"的做法都会把新设计的 PM/回执/事实/验收语义压扁成旧 run 树列表，必须在 30/31 中重新建模。
