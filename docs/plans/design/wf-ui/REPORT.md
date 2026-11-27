结论：两模块方向一致——Work 前台、四层状态、审批与验收分离、单焦点、快照/增量、messageKey 与 kiana-json；但跨文档有硬冲突：00-OVERVIEW P0-4 的 Active/Paused/Closed/Abandoned 生命周期与 30/31 的 10 态不一致，P/G 编号两表各自称唯一来源，31 的对账命名空间与阶段映射也冲突。落地顺序 WP21→WP15/WP22→WP23→WP24；TUI S1–S6、桌面 S1–S7，验收以真实入口、无 mock、CAS/租约/断线/无障碍/性能门为准。被核查否掉的引用：[]。

---

# Kiana Work 交互设计总报告（TUI / Desktop）

日期：2026-11-27  
范围：模块 30（TUI Work 交互）、模块 31（Desktop Work 交互）、WP15/WP21/WP22/WP23/WP24 v2、四份 UI 审计。  
说明：本报告落盘于 `/tmp/kplan/wf-ui/REPORT.md`；正文由 REPORT.agent.md 整理生成，§8 为第二轮协议对齐核对追加。

## 1 两个模块的设计决策与线框

共同主线：两端都不再把会话、图或按钮当真相，而以 Work 账本为唯一权威；L1–L4 四层完成语义不合并；审批、验收、事实、提交各自分层；只消费协议快照/增量；每个可操作控件映射封闭命令；未接入对象显示“未接入·阶段·文档链接”，不做假按钮。

### 1.1 模块 30（TUI）设计决策

| 编号 | 决策（每条一句话） |
|---|---|
| D1 | 默认内联保留主屏与 scrollback，`F2`/`/work board` 才进 alt-screen 三栏工作台，退出恢复 scrollback 与草稿。 |
| D2 | 一条会话流加 Work 透镜，L1 `RunStateView`、L2 `ReceiptStatus`、L3 `Verdict/GateOutcome`、L4 `WorkLifecycle` 四层固定词汇不合并，缺层显示未知或未提交。 |
| D3 | 15 类高频对象各有默认形态、展开形态、可执行操作与来源版本，默认形态须在 80×24 可读，按钮必须映射封闭命令枚举。 |
| D3A | 契约 §1 其余对象逐项给入口或“未接入·阶段·文档链接”，不得用假按钮占位。 |
| D4 | 只消费 `AttentionRequest` 的 `DeliveryLevel`，Passive/Inbox/Active/Immediate 分别映射状态带、收件箱、覆盖层、阻塞覆盖层，本地节流 ≤6 次/小时/客户端、同 Work ≥90 秒、blocking 豁免，阈值升为平台规则需 R95a。 |
| D5 | 单焦点，focus lease 10 分钟/60 秒续约，`focus.use {work_uid, expected_epoch}` 单写者，`view_pin` 只含前台面板、滚动位置、折叠状态三件本地事，深链只预选，V1 不做自然语言切焦点。 |
| D6 | 审批卡与 `F5` 审批中心同源，16 字段 binding、TTL 默认 10 分钟可配 1–60、`decision_seq` CAS、默认动作拒绝、批量只拒绝、暂停走独立 `set_run_control`、`ApprovedPendingExecution` 固定“已批准待执行”、`OutcomeUnknown` 不写失败。 |
| D7 | 五类空态分开，结构化错误六字段（`messageKey`/`messageArgs`/`docUrl`/`traceId`/`retryAfterMs`/`suggestedAction`），跨进程断连只读并按 watermark 重取，恢复卡九动作，三个 `NeedsManualReconciliation` 命名空间（Work/验收/连接器）分开。 |
| D8 | `KIANA_A11Y` 线性输出、固定语义块顺序、颜色非唯一编码、messageKey+args、locale 协商、统一 bidi/宽字符 sanitizer。 |
| D9 | attach ≤150ms、daemon 冷首屏 ≤1.5s、33ms 合帧、120×40 p95 ≤16ms、200×50 ≤40ms、空闲 CPU ≤5%、内存增量 ≤30MB、证据 4KiB 摘要/64KiB 展开/32KiB 分页，只有回执、验收、生命周期变化与显式证据进入 scrollback。 |
| D10 | 两端共用统一 sanitizer，通知固定模板，OSC 9 仅在支持且开启时发送，OSC 777/52 默认关闭，OSC 7501 只映射 L1，失败不阻塞。 |
| D11 | 终端能力 L0–L6 与断点 120×40 / 80–119 / 60–79 / 40–59 或 15–23 / <40 或 <15，40×15 最小承诺覆盖看 Work 与四层、开收件箱、完成审批或拒绝、退出，且每个 Alt 快捷键有斜杠等价。 |
| D12 | 只消费 `ForegroundSnapshot/Delta` 与结构化命令回执，共享类型落在 `kiana-session-core/src/work_protocol.rs`，全部走 `kiana-json`，不本地维护 unread/审批/账本，写命令带幂等键与 CAS。 |

线框清单（模块 30 §6）：

- §6.1 120×40 标准工作台（F2，alt screen）
- §6.2 80×24 窄屏（两区折叠）
- §6.3 60×20 最小模式
- §6.4 收件箱与 ReturnView（F4）
- §6.5 审批卡（覆盖层）
- §6.6 回执与证据展开

### 1.2 模块 31（Desktop）设计决策

| 编号 | 决策（每条一句话） |
|---|---|
| D1 | 五路由 `/work`、`/work/:uid`、`/inbox`、`/approvals`、`/settings`，默认最近焦点 Work，Lens 默认收起，Simple/Work 渐进披露，≥1440 三栏、1024–1439 两栏、<1024 单列，建议最小 960×600。 |
| D2 | 一个客户端一条主时间线，切换 Work 只切 focus 与 Lens 不新建会话，发送带 `expected_focus_epoch` 与 idempotency key，卡片是 Lens 投影不落聊天消息。 |
| D3 | 15 类高频对象按默认/展开/操作/来源渲染，卡片带 `as_of_seq/revision`，未知、未验证、待复核、过期各有独立词。 |
| D3.2 | 计划/合同面板同 revision+hash 渲染 `PlanDocument`/`PlanGraph`，approve/reject 走 `work.command` + CAS，超过 8 次修订才出现 force-accept，缺读模型显示“未接入（06/S3）”。 |
| D4 | `DeliveryLevel` 映射 Passive 标题计数、Inbox 收件箱不弹窗、Active 前台 toast、Immediate 系统通知+托盘闪烁仅 blocking 或不可逆，本地节流 ≤6 次/小时/客户端、同 Work ≥90 秒、blocking 豁免，系统通知只 Open。 |
| D5 | 单焦点，`⌘1..9` 本地 recent 与 `⌘K` 服务端候选分离，focus lease 10 分钟/60 秒，`view_pin` 仅本地，子 Work 不进焦点候选，V1 不做自然语言切焦点。 |
| D6 | 只消费 snapshot/delta，维护 `last_seq`，gap >500 事件或 >1MiB 丢弃增量重取，不本地补洞，写域按 focus epoch、`decisionSeq`、`AcceptanceKey`、`claim_epoch` 单写者，提交 read-your-writes 显示 held/syncing/committed/failed，协议 JSON 走 `kiana-json`。 |
| D7 | 主窗唯一单实例，迷你窗 640×168、`Alt+Space`、不持 sidecar 连接只转发并带 idempotency key，主进程不可用显示“未发送”，托盘不含批准/拒绝，通知只 Open 预选，置顶探测失败降级，Wayland 不承诺。 |
| D8 | 五类空态、八字段 `UiError`（`state`/`reason`/`messageKey`/`messageArgs`/`docUrl`/`traceId`/`retryAfterMs`/`suggestedAction`）、sidecar 退避 250/500/1000ms×3、离线只读不排队不重放、恢复卡九动作、三个 `NeedsManualReconciliation` 命名空间分栏、迟到结果只作历史。 |
| D9 | 审批中心双栏，队列按服务端 `deadline_at` 与严重度排序，详情完整 16 字段 binding 与完整 payload，默认焦点拒绝，TTL 默认 10 分钟可配 1–60，`decisionSeq` CAS，批量只拒绝，暂停独立，九态独立文案。 |
| D10 | `Verdict` 三态与 `GateOutcome` 五值永远并列，用户只有五个动作，`UserAcceptedUnverified` 二次确认，验收 TTL 7d/24h/72h，迟到结果只作历史，事实 Current/Historical/Unknown，证据 stale/missing 警告但 gate 决定。 |
| D11 | 全键盘可达、审批 `alertdialog`/焦点陷阱、live region 分级、200% 缩放/320px、zh/en、messageKey+args、locale 原子切换、CJK 尾部不截断与 bidi 隔离。 |
| D12 | 主窗 ≤1.5s 冷/≤500ms 缓存、首屏 ≤300ms 200 Work、33ms 合帧 p95 ≤16ms、回显 ≤50ms、虚拟化 200/页 100、diff >2MiB 摘要、图片 ≤20MiB/PDF ≤50 页、空闲 CPU ≤5%、内存 ≤300MB、Lens ≤100ms。 |
| D13 | 严格 CSP、按窗口 capability、token 只在 Rust 主进程、stdio 单行 8MiB、workspace jail、深链只预选、签名更新/回滚/kill switch、敏感权限默认拒绝、本地缓存不是写依据。 |
| D14 | 诊断页只读连接、水位、重启、错误、性能、`CompileReport` 元数据、各面板 source_version，导出前预览脱敏，遥测默认关闭。 |
| D15 | 两端共享 view model、协议与文案键，parity 表只登记差异不另造契约，桌面增强须有 TUI 文本等价，TUI-only 桌面不模仿，未接入对象显示“未接入+阶段+链接”。 |

线框清单（模块 31 §6）：

- §6.1 主工作台（Work 模式，Lens 收起）
- §6.2 Simple 模式（同一 Work，渐进披露）
- §6.3 迷你浮窗（640×168，全局热键）
- §6.4 收件箱 + ReturnView
- §6.5 交接包一分钟视图
- §6.6 审批中心
- §6.7 Worker / Sub-PM 树 + 回执抽屉
- §6.8 断线 / 宿主崩溃

线框是设计稿，不是已实现界面；S1/S2 先落主窗与工作台骨架，S3+ 才落审批、验收与对象面板。

## 2 旧计划的主要问题与 v2 对应改动

总判断：四份审计的共同结论是旧计划“工程正确、产品模型过时”，把会话、WorkGraph、按钮、通知当成 Work 真相；v2 的主线是“先让 UI 不说谎”，再谈丰富度。下表 AT/AD/AP/AW 分别指 `audit-tui.md`、`audit-desktop.md`、`audit-protocol.md`、`audit-work.md`。

| # | 旧计划问题（证据） | v2 对应改动（证据） |
|---|---|---|
| 1 | 以 WorkGraph、会话侧栏、只读 `/work` 列表为主，Work 是会话附属（AT §2 第 1–2 行；AD §2 第 1/12 行；AW §2）。 | Work-first IA：`/work` 是 Portfolio、`/work/:uid` 是 Work 前台、F2 是工作台、F4 是收件箱；WP15 v2 删除只读 `/work` 作为 Work 前台，WP22 v2 删除 WorkGraph 与 session sidebar，WP23/WP24 改为五路由与工作台骨架。 |
| 2 | 完成等于 agent 自报、`WorkVerification` 或单一 status，accept 被当终点（AD §2 第 3/19/26 行；AW §2；AT §2 第 3/22 行）。 | 四层完成语义：L1 RunStateView、L2 ReceiptStatus、L3 Verdict/GateOutcome、L4 WorkLifecycle 不合并；PM 只能 submit，gate 是唯一完成写入者；30 D2、31 D10、00-OVERVIEW P0-5、WP21 v2 R1–R10。 |
| 3 | 审批是 `permission_card` 三按钮 + 固定 600000ms，审批与验收同层（AD §2 第 4–6 行；AP §2 第 3/6/7 行；AW §2）。 | 审批中心：9 态、16 字段 `ApprovalBinding`、`decisionSeq` CAS、TTL 默认 10 分钟可配 1–60、批量只拒绝、默认拒绝、暂停独立；30 D6、31 D9、WP21 v2 D2/D4/D5。 |
| 4 | 协议是单体 `work.get`、`work.list` 旧字段、回执恒空、事件无 Work 维度、冻结 v=1（AP §2 第 1/2/5/10/12 行）。 | 协议 v3：`ForegroundSnapshot/Delta`、`watermark_seq`、5 类前台事件、17 个读分区（19 个方法名）、回执与证据一等对象、三套独立 ack、`schema_version` 与 Unknown；WP21 v2 N1–N19、30 D12、31 D6。 |
| 5 | 计划、Sub-PM、组合对象缺席，只有 WorkGraph/agent 树（AD §2 第 2/17 行；AP §2 第 9 行；AT §2 第 4 行）。 | `PlanDocument`/`PlanGraph` 同 revision+hash、CAS 批准、>8 修订才 force-accept；Sub-PM 是 depth-1 child Work；PortfolioSnapshot；31 D3.2、30 D3、WP21 S4、WP24 S5。 |
| 6 | 注意力、收件箱、ReturnView、handoff 缺席，`ui.request` 混用，通知只在 turn end（AD §2 第 28/29 行；AT §2 第 19/23 行；AP §2 第 8 行）。 | `AttentionRequest`/`DeliveryLevel`、通知 outbox、Inbox read≠ack、ReturnView 四段三动作、`HandoffPacket` 五段；30 D4/D7、31 D4/D8、04 D6。 |
| 7 | 单 active session、全局 cookie、全局写开关、双客户端 first-wins（AP §2 第 11/13/14/15 行；AT §2 第 17/21 行；AD §2 第 20 行）。 | 客户端注册与能力协商、focus lease 10 分钟/60 秒、`decisionSeq`/`AcceptanceKey` CAS、writer lease、三套 ack；WP21 S2/S5/S6、31 D5/D6。 |
| 8 | 只有连接 banner 与空数组，无离线/重连，单对账 banner（AT §2 第 16 行；AD §2 第 7 行、§3.2/§3.9；AP §3.2/§3.9）。 | 五类空态、六/八字段错误、sidecar 退避、离线只读不重放、恢复九动作、三个对账命名空间；30 D7、31 D8。 |
| 9 | a11y、i18n、窄屏、性能被整体延期（AD §2 第 24 行、§3.3–§3.7；AT §3.3–§3.7/§3.11）。 | 从 S1/S2 就带 `KIANA_A11Y`、messageKey、尺寸矩阵与性能预算；30 D8/D9/D11、31 D11/D12、WP22 S8、WP23 S16。 |
| 10 | 键位冲突、F3 已占用、没有 `app.work.*` 命名空间、Alt 无斜杠等价（AT §3.4；AD §3.4；30 G5；WP24 v2 AC52）。 | `F2`/`F4–F10`、`Alt+1..9` 与斜杠等价，新 `app.work.*` 段不覆盖现有 id，F3 保持原义；30 §7.2、WP15 v2 S1/S2、WP24 S2/S6。 |
| 11 | 通知/托盘可直接批准，Escape 等同拒绝，危险默认聚焦拒绝（AD §2 第 6/16 行；AT §2 第 7 行；AW §2）。 | 系统通知只 Open、托盘无批准、默认决定是拒绝但需显式操作、Escape 只做非破坏动作、批量只拒绝；30 D6/D10、31 D7/D9。审计建议“默认焦点按最安全可执行项，不是永远拒绝”，与两模块的“默认拒绝”有张力，需确认是安全策略还是交互默认。 |
| 12 | Tauri 进根 workspace、GUI 直连 daemon、每 workspace 一个 sidecar（WP22 v2 D14；WP23 v2 删除项；31 S1）。 | `desktop/` 独立 workspace，根 workspace 只加 `kiana-host`/`kiana-desktop-core`/`kiana-pty`（32→35），`kiana-host` 走 stdio JSONL、复用 `new_current_thread`+LocalSet、`CancellationToken`、`SessionWriterLease`；31 S1、WP23 工程硬约束。 |
| 13 | 只读 `/work` 目标、裸 accept/reject、`accept --force`、`/work reject` 走 `finish_work_verification`（AT §2 第 1/3 行；AW §2；30 G7；WP24 v2 16 行处置表）。 | 删除只读 `/work` 目标与 AC07–AC10，取消裸 accept/reject，`/work reject` 改道经 `verify_work` 或受审计 `reject_work`，`finish_work_verification` 收窄为 crate-private/测试限定；30 S4、WP15 v2、WP24 S4/S5。 |
| 14 | 只有 happy-path E2E 与 accept endpoint，没有双端竞态、故障注入、断线恢复（AD §2 第 19 行、§3.10；AW §3.10；AT §3.10）。 | 六层测试 + 3 个 E2E + 故障注入 + 双客户端竞态 + blocked 不得 mock；WP22 S0/S10、WP23 S16、WP24 AC39–AC44/AC52。 |
| 15 | 跨文档遗留：00-OVERVIEW P0-4 已裁定 Work 生命周期为 `Active/Paused/Closed/Abandoned`、`Accepted` 是某次 submission 的验收事实，但 `ui-contract.md` §1 仍是 10 态，30 D2/§8.1 与 31 D10 仍把 `Accepted` 当 L4，31 §9.5 自己又说要“避免把 Accepted 当 Work 终态”（00-OVERVIEW P0-4；ui-contract §1；30 D2；31 D10/§9.5）。 | v2 未消除：必须先统一生命周期与验收事实，再冻结协议 fixture；若改枚举，已持久化的 10 态 `WorkLifecycle` 必须版本化迁移、双读与回滚，不能直接改字节。 |
| 16 | daemon `app.rs:2767` 用 `serde_json` 旁路、schema 分叉，无 seq/replay（AD §2 第 23 行）。 | 所有协议 JSON 走 `kiana-json`，manifest/schema 生成与校验，golden fixture 字节锁；WP21 S1、30 D12、31 D6、WP23 工程硬约束 3。 |

## 3 TUI 与 Desktop 对等表摘要

两表都声称自己是唯一来源：30 §9.1 说 P01–P18 是“两端对等结论的唯一来源，模块 31 只引用不另写结论”；31 §9.1 说 P01–P19 是“两端共享清单的唯一定义”。这是硬冲突，且同一 ID 的含义不同。按语义汇总如下。

模块 30（P01–P18）：

- `same` 10 项：P01、P03、P04、P07、P08、P10、P11、P12、P13、P15。
- `desktop-enhanced` 6 项：P02 会话/时间线、P05 绑定与改参、P06 证据、P09 预算、P14 通知、P16 计划/合同。
- `desktop-only` 1 项：P17 桌面窗口/富媒体/多栏。
- `tui-only` 1 项：P18 alt-screen 工作台与终端降级。
- `gap` 0。

模块 31（P01–P19）：

- `same` 13 项：P01、P02、P03、P05、P06、P07、P08、P09、P10、P11、P13、P14、P19。
- `desktop-enhanced` 3 项：P04 证据、P12 预算、P15 通知。
- `desktop-only` 2 项：P16 迷你窗/托盘/热键、P17 富媒体预览。
- `tui-only` 1 项：P18 alt-screen 工作台。
- `gap` 0。

按语义合并的共同结论：

- 两端 `same`：Work 头与四层状态、收件箱/ReturnView、审批卡与审批中心、事实与 needs_review、验收三态与 GateOutcome、CompileReport、Sub-PM 树、记忆候选、handoff 一分钟视图、focus lease。
- 共同 `desktop-enhanced`：证据分层读取、预算账本、通知投递与 ack；桌面多一种表现，TUI 必须有文本等价路径。
- 30 独有 `desktop-enhanced`：会话/时间线、完整绑定与改参、计划/合同结构化审阅；31 的正文虽有对应面板，但表里没有同 ID 行。
- 31 独有 `desktop-only`：迷你窗/托盘/全局热键；30 的 P17 把桌面窗口、富媒体、多栏合并为一行，未单列迷你窗/托盘/热键。
- 两端 `desktop-only`：富媒体预览；两端 `tui-only`：alt-screen 紧凑工作台；两端 `gap` 均为 0，但这是设计目标，不是实现现状。

ID 冲突的具体例子：

- 30 P02 = 会话/时间线；31 P02 = PM 决策。
- 30 P04 = 审批；31 P04 = 证据。
- 30 P16 = 计划/合同审阅；31 P16 = 迷你窗/托盘/热键。
- 30 P17 = 桌面窗口/富媒体/多栏；31 P17 = 富媒体预览。
- 30 G1–G11 = 实现缺口（文本桥、6 个 RPC、无 snapshot、无 inbox 等）；31 G2–G6 = 对等缺口（迷你窗、富媒体、自然语言切焦点、无 alt-screen、多窗口），31 撤销的“G1”不是 30 的 G1。

结论：设计目标可以对等，但当前两张表的 ID、粒度、唯一来源声明都不能直接作为开发清单。建议以 `ui-contract.md` §1/§2 加共享 fixture 建唯一 registry，P ID 固定、每对象一行、标注 owner 与定义；30/31 的表只引用，不再各自维护“唯一来源”。在此之前，任何按 P 编号排期的做法都会造成两端实现漂移。

## 4 落地顺序与每阶段验收

### 4.1 总依赖链

`WP21 → WP15 / WP22（并行）→ WP23 → WP24`。

- WP24 S1 可与 WP21 并行；S2 起必须等 WP21；S12/S13 必须等 WP23。
- 任何硬依赖缺失，对应 AC 记 `blocked`，不得 mock、不得单端替代、不得计通过。
- AC41–AC44、AC50、AC51 另记 `deferred`；即使硬依赖满足也不自动解冻，必须等 WP-D3/WP-D6 合入并通过 Work v3 认证。
- TUI S1 是进程内 `LocalForegroundSource`，不是 daemon 客户端；跨进程断线语义只对 JSONL 客户端生效。

### 4.2 上游计划阶段门

| 计划 | 阶段 | 关键退出条件 |
|---|---|---|
| WP21 控制面协议 | S1 协议内核 → S2 身份与配对 → S3 快照与增量 → S4 读面 → S5 写面 → S6 多客户端 → S7 状态面 → S8 宿主与 daemon → S9 兼容与迁移 → S10 安全/无障碍/性能/门禁 | envelope/manifest/错误码/分帧/kiana-json 通过；`hello` 能力协商与只读降级；snapshot/delta/watermark/replay；17 读分区 19 方法；`work.command` 闭集/幂等/CAS/审批九态/焦点/claim/三 ack/取消；writer lease 与双端竞态；八字段错误/断线/OutcomeUnknown；`kiana-host` 生命周期；legacy 39 fixture 字节锁与事件目录迁移回滚；安全/axe/消息键/criterion/DoD。 |
| WP22 桌面 MVP | S0 协议门 → S1 shell 与 host 骨架 → S2 只读前台 → S3 对象接入 → S4 写路径与审批 → S5 收件箱与注意力 → S6 验收闭环 → S7 恢复与加固 → S8 性能与 a11y/i18n → S9 打包 → S10 收口 | S0 锁定 WP21 v3 桌面子集、fixture/golden、gen-types、`kiana-host --print-schema`，错误码/命令集与 WP21 相等；S1 启停 100 次无孤儿、`--smoke` 正确、CI 不拉 webkit；S2 真实 daemon ≥3 Work；S3 15/15 行有入口或未接入登记；S4 审批→执行→回执 E2E、双连接重放首个写赢；S5 三套 ack 不互推；S6 提交/补证/接受未验证三 E2E；S7 故障注入确定性 UI；S8 G 组 AC；S9 三平台安装 `--smoke`；S10 全 AC、无 `*.snap.new`。关键路径约 30 人日，含打包与缓冲约 37 人日。 |
| WP23 桌面 v1 | S1 独立桌面工程与 CI 骨架 → S2 协议 v2 信封/协商/白名单/映射 → S3 快照与增量 → S4 宿主生命周期与安全 → S5 Work 读模型与四层状态 → S6 对象矩阵与详情 Lens → S7 写路径与计划决策 → S8 验收三态 → S9 审批中心 → S10 收件箱/焦点/通知 → S11 高级对象 → S12 多端与离线 → S13 checkpoint 与文件 → S14 终端/设置/更新 → S15 桌面外壳 → S16 质量与发布 | 独立 `desktop/` 与根 workspace 门；协议 envelope/schema_version/manifest.operations/operation_map/kiana-json golden/稳定错误码；snapshot/delta/seq/replay/gap；sidecar 进程组/token/lease/backoff/exit；四层读模型；15 对象 8 详情页；写白名单/幂等/计划 CAS/澄清；验收闭集/二次确认/TTL/三种对账；审批 16 字段/CAS/批量拒绝/默认拒绝；inbox/focus.use/attention/notify.ack/ReturnView；handoff/Sub-PM/facts/memory/budget/CompileReport；双端竞态/离线只读/崩溃重连/TTL；checkpoint list/diff/restore/fs jail；`kiana-pty`/设置单写者/MCP/扩展/更新；多窗/迷你窗/托盘/深链/系统通知；a11y/i18n/性能/安全/三 E2E/签名发布。总量约 76 人日，关键路径约 39 人日，两人约 8–10 周。 |
| WP24 Work 产品化 | S1–S13（见 4.5） | 以真实入口 E2E 与 `blocked`/`deferred` 判定为准；WP21→WP15/WP22→WP23→WP24 链上任何硬前置缺失，对应 AC 不得计通过。 |

### 4.3 TUI S1–S6 验收

| 阶段 | 范围 | 验收（真实入口） |
|---|---|---|
| S1 协议与只读快照（P0） | `ForegroundSnapshot/Delta` 的 Rust 类型与 kiana-json 编码、`LocalForegroundSource`、常驻 Work 头（四层状态/焦点/收件箱计数）、`/work status` 文本桥接升级 | 用真实 `AgentSession`/`DurableWorkStore` 录制快照，不要求 daemon；`cargo nextest run -p kiana-session-core -p kiana-interactive` 的 golden 与 insta 通过；`kiana-rpc-print` 只验 JSONL envelope；注入 source 验证未知 kind 不崩溃、跨进程断连水位与重取；`workbench.readonly=true`；没有 15/16 投影时只覆盖 Work 头与焦点，不宣称四层可验收。 |
| S2 工作台 IA、收件箱与 ReturnView（P0） | F2 工作台、F4 收件箱、ReturnView 三选一、80/60 列降级、read 与 ack 分开、`app.work.*` 键位 | insta 覆盖 120×40/80×24/60×20/40×15；ReturnView 字段与 03 fixture 一致；未读只由 Seen 清除、Dismissed 不影响未读；Esc 优先级测试通过；06 计划读模型未落地前计划卡只显示“未接入”，不渲染假 diff。 |
| S3 审批卡与审批中心（P0） | 卡片字段、`decision_seq` CAS、Conflict、批量拒绝（仅 Reject、限当前页）、F5 排序、`a/A/d/v/e/w/R/f`、暂停独立 | 假时钟 50%/80%/100% 提醒；模块 19 补齐后两端并发决策只产生一个赢家；`ApprovedPendingExecution` 不显示“已执行”；断线重连后的过期审批不可批准；19 未补齐前只验 4 态 `expires_at_ms`、first-wins 与 `ApprovedPendingExecution` 展示。 |
| S4 回执、证据、事实与验收（P0） | Receipt 卡、Evidence 分层展开、Fact 版本与 needs_review、Verdict/GateOutcome 卡、无裸 accept、Unverified 固定文案、G7 改道 | Partial 回执永远不渲染成“完成”；证据读取层级与字节上限符合 R67；`/work reject` 不触达裸 `finish_work_verification`（G7 回归测试）；`finish_work_verification` 收窄为 crate-private/测试限定；仅现有 `WorkVerdict`/`WorkAcceptanceDecision` 时只做只读卡。 |
| S5 预算、Compile、Sub-PM、handoff、记忆与组合（P1） | `/work budget` 只读、`/work subpm`、`/work memory` 只读、Compile/Fact/Portfolio/Handoff 入口、Sub-PM 深度与分页 | 预算耗尽显示 `Cancelled + Partial` 而不是 `Failed`（R27）；Sub-PM 树不超过 1 层且超限分页；记忆候选接受需确认；pin 与 focus 分离；blocked 项不得伪造数据；`CompileReport/FactVersion/PortfolioSnapshot/HandoffPacket` 未落地前显示“未接入”。 |
| S6 多端 lease、无障碍、窄屏与通知（P1） | `client_id` 注册、`focus.use` 接管、只读横幅、冲突 UI、`KIANA_A11Y`、OSC 开关、i18n catalog、40×15 纯文本、调度/恢复只读面板 | 两端并发交接/断线回收；屏幕阅读器顺序快照；`NO_COLOR`/无色主题对比；tmux/SSH 伪终端矩阵；sanitizer 属性测试；10/20 读模型未落地时恢复/调度面板显示“未接入”。 |

阶段依赖：S1 是所有阶段前置；S2/S3 可并行；S4 依赖 S1 的 15/16 投影；S5 依赖 S4 且受 blocked 行约束；S6 横切，可在 S2 后开始。功能开关：`workbench.enabled=false` 默认，`workbench.readonly=false` 默认；S1/S2 用 `enabled=true & readonly=true`，S3+ 才允许写。

### 4.4 Desktop S1–S7 验收

| 阶段 | 范围 | 验收（真实入口） |
|---|---|---|
| S1 只读骨架 | 新建 `desktop/`（Tauri 2+React，独立 workspace，不把 Tauri 依赖带入根 workspace）与 `crates/kiana-host` sidecar（根 workspace，仅依赖 `kiana-rpc-print`/tokio，无 Tauri）；`new_current_thread`+LocalSet、`CancellationToken`、`SessionWriterLease`；令牌握手、进程组、stdio JSONL；v0 `ForegroundSnapshot`；主窗只读 | 真实 daemon/真实 Work 可见；无 mock；杀宿主出现断线 banner；不提供写命令；`cargo check -p kiana-host` 在根 workspace 通过。 |
| S2 写通路 | `submit_prompt`、`work.command`（plan/contract/acceptance/`set_run_control` pause）、`approval.decide`、`inbox.read`/`inbox.ack`、`notify.ack`、`attention.claim/response`、`focus.use`；幂等键、held/unknown、CAS 冲突、Rust 白名单 | 桌面创建并继续一个真实 Work，TUI 同刻可见；桌面批准后 TUI 显示已决定；提交中断不重复副作用；所有验收路径经 gate 命令，不调用 `finish_work_verification`。 |
| S3 对象全覆盖 | D3 的 15 类 + D3.1 矩阵 S3 行；验收 CAS、证据文本/diff、事实、预算、记忆候选、CompileReport、Sub-PM 树、交接包五段 | 桌面独立走通“目标→决策→派工→回执→三态验收”；矩阵 15/15 行均有入口或未接入登记，人工核对清单通过；handoff 与 TUI 同为 `same`。 |
| S4 注意力与治理只读 | DeliveryLevel 通道、≤6 次/小时、DND、托盘徽标、系统通知、ack 事实；治理页只读（Profile/工作区/集成/记忆/恢复/审计/模型/连接器/调度/Portfolio） | 20 条脚本化注意力事件下 Active+Immediate ≤6，blocking 不丢；点通知只打开预选；治理页每个字段来自真实读模型，无读模型显示“未接入”。 |
| S5 多端加固 | snapshot/delta 空洞重取、租约冲突、审批/验收 CAS、通知去重、深链、离线只读 | 双客户端竞态只有单赢家；注入 seq gap 后自动重取；深链不抢焦点；恢复不重放。 |
| S6 桌面增强 | 迷你窗、全局热键、托盘菜单、图片/PDF 预览、多窗 capability、置顶探测 | 热键冲突可见；主进程不可用时迷你窗显示“未发送”；Wayland 有降级；负向 IPC 测试通过。 |
| S7 质量与发布 | a11y、i18n、性能预算、安全审计、更新签名/回滚/kill switch、诊断导出 | axe 无 critical；屏幕阅读器清单通过；参考机 p95 达标；CSP/白名单负测；签名更新可回滚。 |

阶段依赖：S1/S2 是硬前置；S3 起可按对象/模块并行；S4 治理页先只读；S6 平台 spike 可提前，但不得阻塞 S1–S3。

### 4.5 WP24 切片验收

| 切片 | 依赖 | 覆盖 AC / 退出条件 |
|---|---|---|
| S1 只读 CLI 与账本 | 无，可与 WP21 并行 | AC01–06、AC11–19、AC37、AC38；`kiana work list/show/check/audit`、退出码、活会话保护、legacy 只读。 |
| S2 协议消费与工作台骨架 | WP21 | AC07、AC39、AC40；`kiana-session-core/src/work_protocol.rs` 为 wire 类型唯一来源、`LocalForegroundSource`、envelope/水位/去重、F2 三栏与四层状态带。 |
| S3 收件箱/ReturnView/焦点 | S2 | AC08、AC42；F4、ReturnView 四段、`focus.use`+`expected_epoch`、`FocusChanged`、`Alt+1..9`。 |
| S4 审批卡与中心 | S2、WP12 审批对象 | AC10、AC45 审批相关格；TTL/9 态/`decision_seq` CAS/16 字段/批量只拒绝；封裸旁路 G7。 |
| S5 对象面板与验收三态 | S3、S4、模块 13/16/19/27 | AC09、AC41；回执 12 字段、证据分页、事实陈旧、预算祖先、CompileReport、Sub-PM 树、handoff、记忆候选、acceptance submit/close/reconcile。 |
| S6 多端/无障碍/窄屏/通知 | S3–S5 | AC43、AC45–AC49；焦点租约、A11Y、尺寸矩阵、状态矩阵、通知预算、渲染安全。 |
| S7 离线 check 与 `--ci` | S1 | AC11–14；文件族、不可判定、证据门、单行 CI 输出。 |
| S8 审计包 | S1 | AC15–19、AC33；确定性信封、来源完整性、原子写、有界转录、跨入口。 |
| S9 worktree 创建 | S1、WP07 软 | AC20–23；`--worktree`、slug、脏携带、信任继承。 |
| S10 worktree 生命周期 | S9 | AC24–26、AC37；resume 拒绝、list/remove、孤儿清扫。 |
| S11 drop-ins/MDM | WP01/WP03 | AC27–32、AC35、AC36；Managed/Enterprise 目录、优先级、macOS/Windows/Linux。 |
| S12 Desktop 对等/安全/E2E | WP22、WP23、S2–S6 | AC44、AC50；五路由、CSP/能力、sidecar 生命周期、跨端交接与 Playwright。 |
| S13 CI 示例与文档 | S7、S8 | AC34、AC51、AC52；`examples/ci/work-gate.yml`、WORK-OPERATIONS、可用性脚本。 |

`deferred` 规则：S3/S5/S6/S12/S13 中映射到 AC41–AC44/AC50/AC51 的判定一律记 `deferred`；解锁条件是 WP-D3 与 WP-D6 合入并通过 Work v3 模式认证，且 WP21（审批/竞态/焦点）与 WP23（多客户端）对应 AC 通过；解锁前可先实现与留证，但不得计通过、不得以 mock 或单端替代、不得作为 v3 认证依据。

### 4.6 通用验收门与指标

硬门：

- 每阶段必须在真实入口可演示、可自动复现；不允许用“历史回归总数”替代。
- `blocked` 不得 mock，`deferred` 不得计通过；`*.snap.new` 不得提交。
- 主程序单线程 `LocalSet`；`!Send` 状态不得搬到多线程；取消沿调用链用 `CancellationToken`，不用轮询/超时替代。
- 落盘、协议、模型 JSON 一律 `kiana-json`；不得直接 `serde_json`。
- 依赖不升级；新增依赖须同步 `ARCHITECTURE.md` 附录 A；Tauri 依赖只进 `desktop/` 独立 workspace。
- 根 workspace 32→35：只加 `kiana-host`、`kiana-desktop-core`、`kiana-pty`；`portable-pty 0.9.0` 只进 `kiana-pty`。

指标（均为设计目标，不是已测结果）：

| 指标 | TUI 30 | Desktop 31 |
|---|---|---|
| 60 秒选择正确率 | ≥85%（n=12） | ≥85%（同判据） |
| 误批率 | 不可逆 0；总体 ≤5% | 关键风险 0；总体 ≤2%，但文中称“取模块 30 的更严阈值”，与 30 的 5% 不一致 |
| 误读完成率 | <5% | 未单列 |
| 打断频率 | ≤6 次/小时 | ≤6 次/小时，相关性 ≥4/5 |
| ReturnView 首屏 | p95 ≤300ms | ≤1s |
| 恢复 | ≤5s | ≤5s，静默写 0 |
| 审批中位时延 | ≤20s（n≥8） | 未单列 |
| 降级布局 | 40×15 100%；60×20 ≥95% | 未单列 |
| handoff 判断 | 未单列 | 正确率 ≥80% |
| 全链成功率 | 未单列 | ≥90% |
| a11y | 未单列 | ≥90%；SUS ≥75 |
| 内存 | 增量 ≤30MB | ≤300MB |

30 §12.1 说“本表与 §12.3 是 30/31 的唯一评测口径；31 §12.1 只引用不复制”；31 §12.1 也说“只引用同一份口径，不各自复制阈值”，但实际又复制了一张阈值表，且 2% 与 30 的 5% 不一致。应以模块 22 共享评测表收口，30/31 只保留分端采集方式与阈值理由，不再各写一套数。

## 5 未解决风险

模块自报的前三风险：TUI 是 X1 窄终端/SSH 审批截断、X2 多端决策/交接竞态、X3 四层语义被误读为完成；Desktop 是 1 WP21 协议未最终定稿、2 Tauri/WebKit 平台差异、3 审批自动化偏倚或本地节流遮蔽 blocking。下面是合并后的未决清单，含跨文档新增项。

| # | 风险 | 证据/现状 | 影响 | 建议 |
|---|---|---|---|---|
| 1 | ~~Work 生命周期未统一~~（已解决，2026-11-27 复核） | 00-OVERVIEW P0-4 已按 02 D5 裁定为十态（`Archived` 为终态）；`Accepted` 是 Work 级验收终态，“继续工作 = fork 新 Work”由 02 D5 规则 4 统一；30/31 的 L4 引用同一枚举。先前“Active/Paused/Closed/Abandoned”的表述已删除。 | 无（若 30/31 仍写四态即为遗漏，已核对无）。 | 保留回归测试：`WorkLifecycleView` 枚举集合 == 02 D5 枚举集合；UI 不新增“完成”布尔。 |
| 2 | ~~P/G 编号两表各自称唯一来源~~（已解决） | 31 已改为产品参考 `PR1–PR9`、跨面差异 `X01–X19`，并在开头声明“对等结论与 P-ID 以模块 30 §9.1 为唯一来源”；30 的 P01–P18 保持唯一。 | 无。 | 新增编号时沿用命名空间：P（对等结论）/X（跨面差异）/PR（产品参考），CI 或人工评审拒绝重名。 |
| 3 | ~~对账命名空间与错误字段不一致~~（已解决） | 31 D8 不再自定义三命名空间，改为引用 M9；`UiError` 统一为 WP21 §6.12 八字段 snake_case，30/31/WP15/WP24 与 ui-contract 同步，`actions/severity` 仅客户端由 `message_key` 映射。 | 无。 | 保留协议 golden fixture 断言八字段；30 的 UI 错误投影允许子集，但不得增删 wire 字段。 |
| 4 | ~~对象阶段映射互相矛盾~~（已裁定：阶段按端独立编号；Handoff 已修） | 阶段编号本就分端：模块 30 用 S1–S6，模块 31 用 S1–S7，并在开头声明“本模块的 S 编号仅指桌面端阶段”，不存在跨端共享阶段表；31 D3.2 的 S3 与 30 的 S4 不构成冲突，各以本端阶段表为准。模块 30 内部的 HandoffPacket 矛盾（D3A 标 S4 vs §11.2 写 S5 blocked）已修：D3A 改为“S4 UI；04 读模型未合入前显式未接入（§11.2 记 blocked，不得 mock）”，§11.2 拆成 HandoffPacket/04 与 CompileReport·FactVersion·PortfolioSnapshot/12·13·28 两行。 | 同一对象的跨端完成度可能不同步（如 Handoff 桌面 S3、TUI S4），需在 S-gate 评审时分别核对。 | S-gate 评审用“对象 × 读模型依赖 × blocked”逐端清单核对；未接入项必须显式 blocked，不得 mock。 |
| 5 | ~~指标阈值冲突~~（已解决，2026-11-27） | 发布门统一为误批“不可逆 0；总体 ≤2%”：模块 30 §12.1 已把 ≤5% 明确为 S2–S4 过渡值，模块 31 §12.1 括号改为“与模块 30 发布门统一”。 | 无。 | 样本量与脚本仍以模块 22 共享评测表为源；30/31 只写分端采集；design target ≠ measured，发布前必须实测。 |
| 6 | 默认拒绝 vs 最安全动作（中） | 30 D6 默认动作 Deny、31 D9 默认焦点拒绝；`audit-desktop` §2 第 6 行建议“默认焦点按最安全可执行项，不是永远 reject”。 | 一律 Deny 可能过度拒绝；一律“最安全”又可能把 pause/hold 误当批准；Escape 语义易混。 | 区分“无决定=Deny”与“默认焦点=最安全可执行项”；Escape 只在审批聚焦时生效且不做持久授权；服务端 `on_silence`/默认动作单一来源。 |
| 7 | 裸 finish 旁路（高，工程） | 30 G7：当前 TUI `/work reject` 走 `finish_work_verification(work_id,false)`；WP24 v2 明确要求封死。 | 任何 UI 都可行绕过验收 gate，四层语义失效。 | 在 S4 前完成改道；`finish_work_verification` 收窄 crate-private/测试限定；加“`/work reject` 不触达裸 finish”回归测试；grep 交互路径 `finish_work_verification` 为 0。 |
| 8 | WP21 未定稿 + blocked 后端 + 不得 mock（高） | WP24 依赖表：WP21 硬先决，未合入 S2 阻塞；模块 03/04/16/19 未合入则 AC08–AC10 记 blocked；30 S1 没有 15/16 投影时只能 Work 头与焦点。 | 桌面 S2+、TUI S3/S4、WP24 S2+ 都可能停摆；若用 mock 验收则违反门禁。 | 先锁协议 manifest/fixture 与错误码；blocked AC 显式登记；用真实 `AgentSession`/`DurableWorkStore` 录制快照；不排“假数据演示”。 |
| 9 | 桌面与宿主尚不存在，依赖边界复杂（高） | 31 §9.5：根 workspace 无 `desktop/`、Tauri、`kiana-host`；WP23 要求 32→35 只加三个非 Tauri crate；31 S1 的 `kiana-host` 仅依赖 `kiana-rpc-print`/tokio 是 v0 骨架，v1 完整依赖另表。 | 打包、CI、代码签名、进程组、权限都未验证；容易把 Tauri 依赖带进根 workspace。 | 先做 S1 骨架与 `cargo check -p kiana-host`；独立 lockfile 与根 workspace 门；新 pin 全部登记 `ARCHITECTURE.md` 附录 A；平台 spike 早做但不阻塞 S1–S3。 |
| 10 | LocalSet/!Send 与 kiana-json 合规（高） | 主程序单线程 LocalSet；TUI 进程内直连 `AgentSession`；桌面 sidecar 用 `new_current_thread`+LocalSet；协议/落盘 JSON 必须 `kiana-json`；旧 daemon 有 serde_json 旁路。 | 多线程化会触发 `!Send` 崩溃/死锁；serde_json 会造成字节漂移与已落盘数据不兼容。 | sidecar 保持单线程 LocalSet；取消用 `CancellationToken`；所有协议 JSON 走 `kiana-json`；加 golden/字节锁与 `serde_json` 禁用检查。 |
| 11 | 多端竞态与焦点租约（高） | 30 X2/31 风险 4；`decisionSeq`、`AcceptanceKey`、focus epoch、`SessionWriterLease` 均设计要求；模块 19 当前只有 4 态/first-wins。 | 双端同时批准/交接可能双决定、丢决定或覆盖验收。 | 19 补齐 9 态与 `decision_seq` 后再验收 S3；双客户端竞态测试为硬门；焦点接管必须 `expected_epoch`；过期审批重连后不可批。 |
| 12 | 窄终端/SSH 审批截断（高） | 30 X1；40×15 最小承诺包含完成审批/拒绝，但审批卡要 16 字段 binding 与完整 payload；80 列也难全显。 | 盲批、误批；小屏用户无法核对 scope/target。 | 40×15 只给摘要 + 强制分页/确认；完整 binding 与 payload 必须可达；tmux/SSH 伪终端矩阵；窄屏不显示“一键批准”。 |
| 13 | 四层语义被误读为完成（高） | 30 X3；`Verdict Unverified`、`GateOutcome StaySubmitted`、`Receipt Partial`、`WorkLifecycle Submitted` 都容易被读成“完成/失败”。 | 用户把未验收当完成、把 Partial 当失败；验收决策失真。 | 固定词汇与符号，禁止合并；`is_complete` 唯一谓词；快照测试断言 Unverified 永不显示 Passed；Partial 永不渲染“完成”；Accepted 与 submission 分层显示。 |
| 14 | 通知噪声与 OSC 注入（中） | 30 X7；OSC 9/777/52/7501；31 风险 3；本地节流是客户端偏好，不是平台预算。 | 打断过多、把 blocking 静音、终端转义注入。 | 统一 sanitizer；OSC 777/52 默认关、7501 只 L1、OSC 9 仅显式开启；blocking 豁免节流；通知只 Open；固定模板与 messageKey。 |
| 15 | 性能、a11y、i18n、安全（中） | 30 X8/31 风险 5/6/7/9；TUI p95 16ms、桌面 300MB、CJK/大证据/长列表、200% 缩放、CSP/深链/更新器/sidecar token。 | 后期返工；大 diff/图片/长会话卡顿；webview 或 token 泄露。 | 预算从 S1 就进 CI；axe + 屏幕阅读器清单；伪本地化 +30%；CSP/capability/8MiB/workspace jail；token 只在 Rust 主进程；本地缓存不当写依据。 |
| 16 | Work 结构收益未证明，可用性指标 deferred（中） | 30 X9 引 Agentless 反证（arXiv:2407.01489，96/300=32.00%，$0.70）；31 风险 8 语义漂移；AC41–AC44/AC50/AC51 deferred。 | 复杂树/面板可能只是装饰，验收率不升；人测未做就宣称可用。 | 用 A0/A1/A2/B/C 共享评测；主指标是独立验收率/误判完成率/全链 token 与耗时；无显著收益则裁面板；真实任务 pilot 后再宣称 v3。 |
| 17 | ~~已持久化 10 态迁移~~（不成立，已撤销） | “P0-4 改为 4 态 + 验收事实”的前提已被撤销：00-OVERVIEW P0-4 按 02 D5 裁定保留十态；`work_store.rs:898` 的 `WorkLifecycle` 十态与 02 D5 一致，无需枚举迁移。 | 无。 | 仅当未来确要改枚举时才启用本行的迁移条款（版本化、备份、双读、回滚、fixture）；当前只需回归断言枚举集合一致。 |

## 6 被核查否掉的引用

被核查否掉的引用：`[]`。

核查说明：

- 本次没有新增判定为伪造的标题、作者或 arXiv 编号；凡未独立打开原文的条目，一律按 `[转引]` 或 `[unverified]` 处理，不作为已核实结论。
- 模块 30/31 的引用说明中已自行删除 Altmann & Trafton（2004）与 JAMIA 自动化偏倚综述，理由是只有作者/结论、无可核查标题或 DOI，无法定位原文；这属于模块作者的删除，不是本次新增否掉，且已无标题可引。
- “23 分钟恢复”已按 Mark CHI '08 原文纠正，不采用；31 只保留实验条件与 p 值，并明确标注该证据强度有限。
- Ghostty OSC 9 的 252 字节、Codex 对 OSC 9 的门控、“18/20 event names”、WCAG 2.2 条款逐字、xterm OSC 约定、Tauri 2 WebDriver/多窗口/热键/托盘一致性、dots/Grok 的尺寸与快捷键，均标 `[unverified]` 或未作为依据；其中 Ghostty 252 字节未被引用。
- 模块 31 §14.3 的论文条目均注明“转引模块 30 §4，本模块未独立打开原文”；arXiv 编号与百分比按转引保留，正式对外引用前必须逐条复核。
- 因此“被核查否掉”的列表为空；上述条目是降级、待复核或模块自行删除，不等同于本次否掉。

## 7 文件清单

| 路径 | 用途/读取方式 |
|---|---|
| `/tmp/kplan/work-design/modules/30-tui-work-interaction.md` | 模块 30 主文档；D1–D12、D3A、§6 线框、§9.1 parity、§11 缺口/阶段、§12 指标、§13 风险、§14 引用；已通读并定位引用。 |
| `/tmp/kplan/work-design/modules/31-desktop-work-interaction.md` | 模块 31 主文档；D1–D15、§6 线框、§9.1 parity/§9.3/§9.5、§11 阶段、§12 指标、§13 风险、§14 引用；已通读并定位引用。 |
| `/tmp/kplan/plan/v2/WP15-commands-tui.v2.md` | TUI 命令与工作台计划；v2 删除/替换、S1–S6、AC、`workbench.*` 开关；已读关键段。 |
| `/tmp/kplan/plan/v2/WP21-control-plane-protocol.v2.md` | 控制面协议 v3；D1–D13 删除、N1–N19、S1–S10、17 读分区/5 delta/三 ack；已读关键段。 |
| `/tmp/kplan/plan/v2/WP22-desktop-mvp.v2.md` | 桌面 MVP；D1–D14 删除、S0–S10、协议门与三平台打包；已读关键段。 |
| `/tmp/kplan/plan/v2/WP23-desktop-v1.v2.md` | 桌面 v1；S1–S16、工程硬约束、32→35、Tauri 独立 workspace；已读关键段。 |
| `/tmp/kplan/plan/v2/WP24-work-productization.v2.md` | Work 产品化；16 行处置、依赖表、S1–S13、AC/deferred 规则；已读关键段。 |
| `/tmp/kplan/wf-ui/audit-tui.md` | TUI 审计；§2 替换表、§3.1–§3.11、通知问题；已读关键段。 |
| `/tmp/kplan/wf-ui/audit-desktop.md` | Desktop 审计；§2 30 行替换表、§3 弱点、生命周期提示；已读关键段。 |
| `/tmp/kplan/wf-ui/audit-protocol.md` | 协议审计；§2 20 项替换、§3 状态/错误/断线、§5 保留项；已读关键段。 |
| `/tmp/kplan/wf-ui/audit-work.md` | Work 语义审计；§2 对象/操作映射、§6 对 30/31 的结论；已读关键段。 |
| `/tmp/kplan/wf-ui/ui-contract.md` | 上游契约；§1 对象/生命周期、§2 操作、§3 R1–R102、§5 M1–M30（含 M9 对账三命名空间）；交叉核对。 |
| `/tmp/kplan/wf-ui/code-tui-host.md` | 当前 TUI/host 代码路径与行号；交叉核对 G7/键位/读模型。 |
| `/tmp/kplan/work-design/00-OVERVIEW.md` | 顶层设计裁决；P0-4 生命周期、P0-5 完成判定；交叉核对。 |
| `/tmp/kplan/feature-gap/04-tui-input.md` | TUI 输入背景；局部核对。 |
| `/tmp/kplan/feature-gap/05-tui-render.md` | TUI 渲染背景；局部核对。 |
| `/tmp/kplan/feature-gap/24-desktop-gui.md` | Desktop 背景；局部核对。 |
| `/tmp/kplan/wf-ui/contract-g1.md` 至 `contract-g6.md` | 存在但不在本次任务输入清单内，未读、未引用。 |
| `/tmp/kplan/wf-ui/ui-design-wf.js` | 存在但不在本次任务输入清单内，未读、未引用。 |
| `/tmp/kplan/wf-ui/REPORT.md` | 本报告落点；正文由 REPORT.agent.md 整理生成。 |

## 8 协议对齐（第二轮核对）

核对范围：模块 30 §8、模块 31 §8、WP21 v2 §6.3/§6.5/§6.5.1/§6.7/§6.12、WP15 v2 AC08、WP24 v2 AC08、`ui-contract.md` §4.1。第一轮 6 个 blocker 在文档层均已闭合；本轮逐项回到文件行号复核，结论如下。行号以 2026-11-27 工作副本为准。

### 8.1 6 个 blocker 与修复位置

| # | blocker | 修在哪个文件哪一节（核实锚点） | 状态 |
|---|---|---|---|
| 1 | 模块 30 `foreground.snapshot`：`focus` 可空、`work_views` 元素字段（header/focus/pending/source_version）未定义、缺顶层 `incomplete` | 模块 30 §8.3（`30-tui-work-interaction.md` L944–948）固定 payload 与元素形状；§8.4（L974–978）重申共用线格式；WP21 §6.5/§6.5.1（L434–438）给定 11 字段 | 已闭合 |
| 2 | 结构化 `UiError` 固定 7 个 camelCase 字段，与 WP21 §6.12 唯一八字段 snake_case 冲突 | WP21 §6.12（`WP21-control-plane-protocol.v2.md` L620–634）唯一 schema 声明；模块 30 §8.3（L953）/§8.4（L978）改为八字段；WP15 v2 AC08 负向（L312）明确禁止回退旧 7 字段 | 已闭合 |
| 3 | W2 使用 camelCase wire 字段（`schemaVersion/sessionId/watermarkSeq/inboxCounts/workViews/fromSeq/toSeq`），`workViews` 元素类型未声明 | 模块 30 §8.4（L978）全面禁止 camelCase wire；WP21 §6.5.1（L438/L440）限定元素只能是 `Vec<WorkForegroundView>`；WP24 v2（L146）定位 `--json/--ci` 为独立 v1 只读 schema、不复用 v3 信封 | 已闭合 |
| 4 | `hello` 请求写成 `{v, client, capabilities, lastSeq, token}`，缺 `protocol/protocol_schema/features`，用 `unsupported_version` 与小写错误码 | 模块 30 §8.3 握手（L955–969）固定六段请求；WP21 §6.3（L342–354）定义协商与 legacy 分支，`min>3` 返回 `E_PROTOCOL_VERSION` | 已闭合 |
| 5 | AC08 要求 ReturnView 展示 counts/summary 与六字段错误 | WP24 v2 AC08（L167–171）改为四段列表、禁止计数/摘要；WP21 §6.7（L511）/AC（L820）固定七字段与零 count；WP15 v2 AC05/AC36 按 §6.7 + §6.12 收紧 | 已闭合 |
| 6 | 桌面 TS 将 `workViews` 声明为 `WorkTimelineView[]` 并手写 `ForegroundSnapshot` | 模块 31 §8.2（`31-desktop-work-interaction.md` L697–746）从 `./generated/schema` 导入；L748/L803 规定 wire 一律 snake_case、类型由 Rust 生成 | 已闭合 |

复核依据（已打开原文核对）：`ui-contract.md` L627/L633、WP21 L438/L440/L500/L502/L519/L620–634、模块 30 L944–948/L955–969/L978、模块 31 L693/L748/L803、WP15 L312、WP24 L146/L169。

### 8.2 复核结果

```json
{"checks":[{"blocker":"模块 30 foreground.snapshot：focus 可空、work_views 元素字段（header/focus/pending/source_version）未定义、缺顶层 incomplete","resolved":true,"residual":"已闭合。§8.3 L944-948 将 payload 固定为 {schema_version,session_id,watermark_seq,focus,candidates,inbox_counts,work_views,incomplete}；focus 必填 FocusResolution 对象，None 唯一合法形状为 {\"resolution\":\"none\"}；work_views 为 Vec<WorkForegroundView>，固定 11 字段（work_uid/header_revision/lifecycle/run_terminal/last_receipt_status/acceptance/budget_summary/attention_summary/timeline_cursor/as_of_seq/incomplete）；顶层与元素级 incomplete 均已定义。残留：外部契约 ui-contract.md §4.1 L627 未同步（见 newIssues）。"},{"blocker":"Structured UiError 固定 7 个 camelCase 字段，与 WP21 §6.12 唯一八字段 snake_case 冲突","resolved":true,"residual":"已闭合。§8.3/§8.4 统一为 WP21 §6.12 八字段（state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action）；旧 7 字段 camelCase UiError 明确废止（WP15 L312 也禁止回退）；actions[]/severity 仅由 message_key 驱动本地渲染，不序列化、不进 fixture。"},{"blocker":"W2 使用 camelCase wire 字段（schemaVersion/sessionId/watermarkSeq/inboxCounts/workViews/fromSeq/toSeq），workViews 元素类型未声明","resolved":true,"residual":"已闭合。W2 被明确定位为 CLI --json legacy 导出，不属 v3 wire；wire 字段一律 snake_case，work_views 元素只能是 Vec<WorkForegroundView>，WorkTimelineView 不得作元素，WorkbenchView 改名 workbenchView 且为纯 UI 聚合。全树 grep 确认无残留 camelCase wire schema 或 WorkTimelineView[]（唯 ui-contract L627 例外，见 newIssues）。"},{"blocker":"hello 请求写成 {v, client, capabilities, lastSeq, token}，缺 protocol/protocol_schema/features，用 unsupported_version 与小写错误码","resolved":true,"residual":"已闭合。hello 固定为 protocol/protocol_schema/client{purpose,locale}/features/token；显式声明不提交 client_id/principal_id/tenant_id/capabilities/last_seq；min>3 返回 E_PROTOCOL_VERSION（unsupported_version 作废）；缺 protocol_schema 或 max<3 走 legacy；错误码只用 E_*。"},{"blocker":"AC08 要求 ReturnView 展示 counts/summary 与六字段错误","resolved":true,"residual":"已闭合（对象为 WP24 AC08；注意 WP15 中 ReturnView 对应 AC05，其 AC08 是审批卡）。WP24 AC08 L167-171 已改写：禁止 unread_count/receipt_count/stale_count/budget_delta/since_you_left，计数改由 inbox.list/snapshot/budget.get/facts.list 获取，UiError 八字段；WP15 AC05/AC36 亦按 §6.7 七字段 ReturnView + §6.12 八字段 UiError 收紧。"},{"blocker":"桌面 TS 将 workViews 声明为 WorkTimelineView[] 并手写 ForegroundSnapshot","resolved":true,"residual":"已闭合。§8.2 L697-746 从 ./generated/schema 导入 ForegroundSnapshot/ForegroundDelta/WorkForegroundView/ForegroundEvent/HostStatus/LinkResolution/UiError；export type WorkViews = WorkForegroundView[]；快照不手写，UiError 为生成物八字段；camelCase 仅在 renderer 边界转换。残留：模块 31 L693 类型名归属表述有误（见 newIssues）。"}],"newIssues":["【存量未同步】/tmp/kplan/wf-ui/ui-contract.md §4.1 L627 仍声明 work_views 为 WorkTimelineView[]，L633 仍称『03 没有 schema version』且快照条目缺 incomplete；与 WP21 §6.5.1（L438：work_views 元素只能是 WorkForegroundView，WorkTimelineView 不得作元素）及已修模块 30/31（含 schema_version/incomplete）冲突，读者会回退到被废止形状，需同步更新。","【改动块附近】/tmp/kplan/work-design/modules/31-desktop-work-interaction.md L693 称 AcceptanceView、BudgetView『直接复用 WP21/契约定义』，但 WP21 定义的是 AcceptanceSnapshot（L500）/BudgetSnapshot（L174、L502），ui-contract 同样是 AcceptanceSnapshot（L200）/BudgetSnapshot（L144）；AcceptanceView/BudgetView 实为模块 30 §8.1 的本地 UI 投影类型（30 L676/L707）。该表述把 UI 类型误挂到 wire 契约，易生成第二套 schema，应改为引用模块 30 的 UI 视图类型或改用 AcceptanceSnapshot/BudgetSnapshot。","【改动块，轻微】/tmp/kplan/work-design/modules/30-tui-work-interaction.md L946 称 WorkTimelineView『只走 detail.read kind=timeline』，但 WP21 §6.5.1 L438 要求先改 manifest 增 detail.read kind=timeline 才可上协议，且 §6.7 L519 的 detail.read kind 白名单目前不含 timeline；该句缺『先改 manifest』前置条件，易被读成现有白名单已支持。"]}
```

### 8.3 新发现（本轮未修）

1. **【存量未同步｜阻断一致性】** `ui-contract.md` §4.1 L627 仍写 `work_views` 是 `WorkTimelineView[]`，L633 仍写“03 没有 schema version”，快照条目也缺 `incomplete`。这与 WP21 §6.5.1 L438（`WorkTimelineView` 不得作 `work_views[]` 元素、上协议须先改 manifest）及模块 30 L944–948 的已修形状直接冲突；读者若先读契约会退回被废止形状。需把 §4.1 表更新为 `{schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`、元素 `WorkForegroundView`。
2. **【改动块附近｜类型归属】** 模块 31 L693 称 `AcceptanceView`、`BudgetView`“直接复用 WP21/契约定义”。经核对，WP21 L500 是 `AcceptanceSnapshot`、L174/L502 是 `BudgetSnapshot`，`ui-contract.md` L200/L144 同名；`AcceptanceView`/`BudgetView` 是模块 30 §8.1 的本地 UI 投影（30 L676/L707）。应改为“复用模块 30 的 UI 视图类型”或直接用 `AcceptanceSnapshot`/`BudgetSnapshot`，避免生成第二套 schema。
3. **【改动块，轻微｜前置条件】** 模块 30 L946 称 `WorkTimelineView`“只走 `detail.read kind=timeline`”，但 WP21 §6.5.1 L438 要求先改 manifest 增该 kind，且 §6.7 L519 的 `detail.read` kind 白名单当前为 `return_view|handoff|approval|evidence|plan_diff|fact|budget|compile_report|audit|receipt`，不含 `timeline`。该句需补“先改 manifest”前置，否则会被读成现有白名单已支持。

### 8.4 新发现的处置（终审同日修复）

- §8.3 的 3 条新发现已在终审同日就地修复，无需下一轮：
  1. `ui-contract.md` §4.1 L627 已改为 `{schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`，元素 `WorkForegroundView[]`（11 字段、含元素级 `incomplete`），并标注 `WorkTimelineView[]` 已废止；L633 说明改为“v3 由 WP21 §6.5 统一补齐…”。
  2. 模块 31 L693 已区分：`WorkHeaderV2`/`AcceptanceSnapshot`/`BudgetSnapshot` 复用 wire 定义，`AcceptanceView`/`BudgetView` 是模块 30 §8.1 的本地 UI 投影、不属于 wire。
  3. 模块 30 L946 已补前置：`detail.read kind=timeline` 必须先在 manifest 增加 `timeline` kind，未改 manifest 前不得上线。
- 另有两处跨文档口径同步修正：30 §12.1 与 31 §12.1 的误批阈值统一为发布门 ≤2%（30 的 ≤5% 仅作 S2–S4 过渡）；30 D3A/§11.2 的 HandoffPacket 阶段矛盾已修（S4 UI，04 读模型未合入前 blocked，不得 mock）。
- §5 风险状态已同步：第 1/2/3/5/17 行关闭或撤销（17 因 P0-4 保留十态而不再成立），第 4 行按“分端阶段编号”裁定并将 30 内部 Handoff 矛盾修掉。仍待处理的是不属本轮协议对齐的工程/产品风险：第 6–16 行（裸 `finish_work_verification` 旁路、WP21 未定稿与 blocked 后端、桌面宿主不存在、LocalSet/`kiana-json` 合规、多端竞态与焦点租约、窄终端审批截断、四层语义误读、通知噪声、性能/a11y/i18n/安全、Work 收益未证明）。
- 本轮可确认关闭、无需再列：错误 schema 八字段、`hello` 形状与 `E_PROTOCOL_VERSION`、快照 payload、`work_views` 元素类型、ReturnView 零 count、对账命名空间（31 已改引 M9）。