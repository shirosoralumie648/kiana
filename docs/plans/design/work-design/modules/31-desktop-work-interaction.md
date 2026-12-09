# 模块 31：Work 交互面 — Desktop（Tauri 2 + React + kiana-host sidecar）

状态：设计稿（2026-11-27）。上游契约：`/tmp/kplan/wf-ui/ui-contract.md`（R1–R102、M1–M30）。本文只描述桌面形态；终端形态见模块 30。文中的每一次“完成”都必须落到 L1–L4 四层之一（R1）。桌面不是“更漂亮的 TUI”：它增加常驻、多窗与富媒体，但不新增任何权威事实。

- 技术前提：Tauri 2 + React；`kiana-host` sidecar 以 stdio JSONL 与主进程通信；desktop 是独立 workspace，`tauri` 不进根 workspace（R101）。
- 双端前提：与模块 30 共享同一套 view model、协议与文案键，不共享渲染代码。
- 阅读顺序建议：§1 → §5 D1–D3（含对象全表）→ §6 线框 → §9 双端对照 → §11 落地阶段。
- 编号约定：本模块的 S 编号仅指桌面端阶段（S1–S7，见 §11.2），与模块 30 §11.2 的 S1–S6 不是同一组阶段；产品参考项用 PR1–PR9（§3），跨面差异项用 X01–X19（§9.1）；Profile 漂移等级 P0–P3 沿用模块 09 的写法，不是产品编号。

## 1 职责与边界

### 本模块负责

1. **窗口拓扑与常驻形态**：主窗（Work 工作台）、迷你浮窗（全局热键唤起）、托盘、系统通知、版本化深链、单实例。定义每种窗口的生命周期、能力集与降级行为。
2. **Work-first 信息架构**：Portfolio / Work（对话 + Lens）/ 收件箱 / 审批 / 设置五个路由；Simple 与 Work 两种模式的渐进披露；1440 / 1024 / 960 三档断点。
3. **对象呈现**：按 `ui-contract.md` §1 的对象目录渲染 15 类高频前台对象（D3），并用 D3.1 的「§1 对象 × 入口矩阵」逐项登记入口、只读快照、CLI 或“未接入”；不声称 §1 全覆盖。
4. **注意力呈现**：只消费 04 的 `AttentionRequest` 与 `DeliveryLevel`，按 D4 映射为桌面通道（应用内 toast、系统通知、托盘、浮窗），执行 ≤6 次/小时的本地展示节流（客户端偏好，不落 ledger、不进协议、不改变 DeliveryLevel）与 DND/按 Work 静音。
5. **多端客户端**：`ForegroundSnapshot` + `ForegroundDelta` + watermark；focus 单写者租约；`view_pin` 本地；审批 `decision_seq` CAS；注意力 claim 租约；通知 ack 水位；read-your-writes 的 held/syncing 状态。
6. **本地优先体验**：启动加速（快照缓存只读）、断线与 sidecar 崩溃恢复、离线只读、无本地重放、结构化错误与 trace_id。
7. **桌面质量契约**：可访问性、国际化、性能预算、长列表与大 diff、200% 缩放与窄窗、CJK 路径与双向文本。
8. **安全边界**：CSP、按窗口的 IPC allowlist、sidecar 进程组与令牌隔离（令牌永不进 renderer）、深链校验、外部链接策略、更新签名/回滚/kill switch、日志脱敏。

### 本模块不负责

- Work 状态、账本与生命周期的权威（模块 02）；验收判定（16）；回执与证据的持久化（15）。
- 注意力该不该产生、分级与截止时间（04）；审批 TTL、绑定与九态语义（19）；通知去重与投递（27）。
- 焦点语义、候选生成与 ReturnView 排序（03）；portfolio 冲突与合并（28）。
- TUI 渲染与键位（30）；服务端读模型投影（WP21/03）。
- **不制造第二套状态机**：桌面上出现的任何状态都来自协议；本地只保存视图偏好与草稿，清除本地状态不得影响权威状态（M23）。

### 四条边界原则

1. **双端同源，不共享渲染。** 与模块 30 共享同一 view model、协议命令与文案 catalog；渲染、键位、通知通道各自实现。任一对象形态只在单端实现，必须登记到 §9.3 的桌面差异项，不得静默降级。
2. **协议只读消费。** renderer 不直连 sidecar、不读账本文件、不自行聚合 Work 状态；所有 JSON 走 `kiana-json`（R99）。
3. **单域单写者。** 焦点由 `focus_epoch` + `owner_client_id` 裁决；审批由 `decision_seq` CAS；验收由 `AcceptanceKey` CAS；注意力 claim 带 `claim_epoch`；通知 ack first-wins。冲突一律显示为可见分支，不做最后写入者获胜。
4. **失败、未知、过期必须可见。** 断线、`OutcomeUnknown`、`NeedsManualReconciliation`、`Unverified`、审批 `Expired/Invalidated` 都有独立词、符号与恢复动作，不折叠成“其他”（R9/R11/R40/R76）。

### 与模块 30 的分工

| 维度 | TUI（模块 30） | Desktop（本模块） | 共享 |
|---|---|---|---|
| 主场景 | 远程/SSH/tmux、键盘流、低带宽 | 本地日常、富媒体、常驻助手 | 同一 Work 账本与读模型 |
| 默认形态 | 内联对话 + F2 alt-screen 工作台 | 单窗 Work 工作台 + 可收起 Lens | “默认是对话，看板是显式工具” |
| 注意力通道 | 状态带、OSC 9、响铃 | 应用内 toast、系统通知、托盘、迷你浮窗 | DeliveryLevel 语义与本地展示节流（≤6 次/小时，不改投递级别） |
| 审批 | F5 覆盖层、80 列字段顺序 | Approval Center 双栏 + 行内卡片 | TTL/CAS、批量只拒绝、安全默认焦点 |
| 证据 | 分级文本读取、32KiB 分页 | 文本 + diff + 图片/PDF 预览（沙箱） | EvidenceId/句柄四态、只读 |
| 多窗口 | 无 | 主窗 + 迷你 + 设置/审计 | 同一 `client_id` 注册模型 |
| 交接 | 深链只预选、F4 收件箱 | 深链 + 系统通知 + 迷你窗 | `HandoffPacket` 与 1 分钟视图 |
| 不共享 | 渲染、键位、OSC | 渲染、键位、窗口/通知 API | — |

**分工判据。** 安全关键对象（审批、验收、事实、预算）两端都必须有完整形态；体验增强对象（富 diff、图片预览、迷你窗、托盘）允许桌面先行，但必须在 §9 标为 desktop-only，且 TUI 至少有文本等价路径。反之，alt-screen 紧凑工作台与 OSC 能力是 TUI-only，桌面不模仿。

### 桌面端明确不做

- 不做 CompanyOS 式组织图、员工头像墙或“公司层级”隐喻；用户已把 CompanyOS 划为独立项目（想法总览 L24）。
- 不在通知、托盘菜单或迷你窗里直接批准/拒绝（R94）；这些入口只能打开并预选。
- 不做自然语言自动切换 Work（V1）；不做离线写、离线审批、CRDT 自动合并。
- 不提供“无证据接受”“测试通过即接受”“自动通过 Unverified”的入口（R2/R11/R73）。
- 不为缺失的后端能力造空按钮或假入口（M28）；未接入的对象显示“未接入 + 文档链接”，并在 §11 登记阶段。

## 2 用户原始想法与扩展

### 2.1 用户明确提出的（原话，含行号）

| # | 用户想法 | 原话摘录（`Kiana_Work_设计想法总览.md`） | 桌面端落点 | 明确没有采纳 |
|---|---|---|---|---|
| U1 | 体感是一个助手 | L7：“用户感觉一直在和同一个助手说话；系统实际围绕可持续的 Work 组织执行。” | 默认单窗一条时间线；Work Lens 可收起；不把首屏做成看板 | 不做“多助手头像列表”或每 Work 一个聊天窗 |
| U2 | 对话体验不变 | L14：“用户体感仍然是一个对话；背后按正在做的工作动态组装上下文。” | 切换 Work 不新建会话，只切 Lens；`view_pin` 只记滚动位置 | 不因切换 Work 清空对话或重建会话 |
| U3 | PM 只思考与指挥 | L16：“Work Agent 只用于思考和指挥……减少 Bash 原始输出进入 PM 上下文，优先给抽象描述和关键结果。” | 决策时间线只给结论、理由与证据定位；Worker 原始输出只进证据抽屉 | 不在决策卡里内联完整 Bash/日志；不把 PM 决策渲染成普通聊天消息 |
| U4 | 动态用人、可有 Sub-PM | L17：“Work Agent 像项目经理，自己决定需要多少员工、怎么安排……特别复杂的项目，可以考虑让 Sub-PM 管局部。” | Sub-PM 树 + Worker 状态 + 预算/权限收窄可视化；子 Work 不进焦点列表（R21） | 不预设固定岗位/组织图；不展示超过 1 层的 Sub-PM 递归（M7） |
| U5 | 多任务反复切换 | L13：“通用 Agent 应能在多个任务之间反复切换……目标是成熟产品，不是只展示一个动态上下文 Demo。” | Portfolio 列表 + ReturnView + 收件箱；快速切换（⌘1..9 / `⌘K`） | 不做最近活动自动切焦点（V1）；不把切换做成模态向导 |
| U6 | 事实复用又准又快 | L18：“通过版本控制或者等方式，让上下文构建拿到正确、及时的事实，而不是每轮重查。” | 事实徽标 Current/Historical/Unknown、`needs_review` 行、依赖决策“依据已变化”标记 | 不显示“记忆已更新”这类无来源的模糊提示；不隐藏失效事实 |
| U7 | 只有入口不算能用 | L19：“不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用。” | 桌面必须走通目标→PM 决策→派工→回执→三态验收全链路；§11 分阶段验收 | 不做只读演示壳；不把“能打开 Work 列表”当完成 |
| U8 | 真实入口与硬门禁 | L51：“聚焦真实 CLI/TUI/RPC 入口和硬门禁；不能用历史回归总数替代这些真实入口证据。” | 每个阶段都有可执行 AC 与真实入口 E2E；桌面 E2E 进验收（§12） | 不用单元测试总数替代桌面入口证据；不用手工截图替代可重复测试 |

### 2.2 从原话推出的五条桌面要求

1. **默认像助手，盘点像工作台。** 打开应用先看到“当前 Work 的对话 + 一行四层状态”，需要时才展开 Portfolio/审批/证据；这与“一个助手”的体感一致。
2. **对象可见但不喧宾夺主。** PM 决策、回执、事实、预算必须以结构化卡片可见，但默认折叠为一行；展开是用户动作，不是系统推屏。
3. **常驻但不打扰。** 迷你窗、托盘、系统通知解决“用户不在主窗前”的场景；默认安静，只有 `blocking` 审批与不可逆风险可升级到 Immediate。
4. **桌面必须能完成全链路。** 目标创建、澄清回答、计划批准、审批、验收、对账都可在桌面完成；计划批准由 D3.2「计划与合同」面板承担。任何一步未实现都必须在 D3.1 矩阵登记为“未接入 + 阶段”，而不是“去 TUI 做”。
5. **双端同时在线是常态。** 焦点、审批、验收、通知都按单写者/CAS/水位设计；用户可以在 TUI 继续，也可以在桌面接管，冲突必须可见。

### 2.3 调研新增（用户未直接提，本文拍板）

| 扩展 | 理由 | 风险控制 |
|---|---|---|
| Simple / Work 渐进披露 | 新用户不应先学 Work 术语；老用户不应被看板淹没 | 默认 Simple；首次创建 Work 时一次性提示；不自动切换 |
| 迷你浮窗 + 全局热键 | 常驻助手的最低成本入口；主窗不必常开 | 无独立连接、转发主窗；热键冲突显式失败；可关闭 |
| 托盘 + 关闭到后台 | 桌面常驻产品惯例；后台 Work 完成可提醒 | 显式偏好；退出与关闭语义分开；托盘菜单不含批准 |
| Approval Center 双栏 | 多审批并发时队列与详情分离，减少误批 | 完整 payload 可滚动不可截断；窄窗强制逐字段确认 |
| handoff 一分钟视图 | 交接包不是日志；新 owner 需在 60 秒内判断能否接手 | 五段固定结构；不内联 transcript；事实版本与预算必须可见 |
| 预算账本 + CompileReport 调试视图 | 预算与上下文是 Work 的两大硬约束；用户需要知道“为什么停/为什么慢” | 只读；元数据不含敏感正文；零模型请求 |
| 跨面差异表（§9.1） | 防止桌面/终端各自演化出不同语义 | 共享 view model 与文案键；缺形态即登记差异项 |

### 2.4 明确没有采纳

- **不做“AI 公司”视觉隐喻**：不出现部门、职级、员工卡片；Work/Agent/Run 是抽象，不是组织模拟。
- **不做首屏 Dashboard**：Portfolio 是路由，不是默认页；默认页永远是当前 Work 的对话。
- **不做通知内批准、托盘批准、迷你窗批准**：R94 只允许打开并预选。
- **不做自动接受/自动通过**：即使测试全绿，也必须走 acceptance gate 三态；`UserAcceptedUnverified` 只由用户显式操作。
- **不做本地 Work 状态副本**：本地只缓存快照用于首屏与断线只读，不作为任何写操作的依据。

## 3 业界与开源怎么做

本节只列实际打开并核对过的本地参考项目（根目录 `/home/ctyun/code/kiana/reference_project/`），以及一个明确标注 unverified 的产品观察。`[opened-source]` 表示本次或审计中实际读取；`[existence-checked]` 表示本次只确认文件存在、行号来自审计。

| # | 项目/产品 | 机制与位置 | 可借鉴到桌面端 | 不适用 / 必须纠正 |
|---|---|---|---|---|
| PR1 | **hermes-agent**（Electron 桌面） | 全局热键迷你输入窗：`apps/desktop/electron/quick-entry.ts:1-55`。640×168、顶部 0.22 位置；窗口**没有自己的网关连接**，把文本转发给主 renderer，走同一条 prompt-submit 路径；提交中继区分 held/等待 echo，超时结果标 **UNKNOWN**，迟到 ack 用于对账而不是丢弃 | 迷你窗只做“捕获 + 转发”，不成为第二个客户端；Unknown 必须可对账；热键被占用时显式返回失败 | Electron API 不能照搬；主窗若崩溃，迷你窗必须显示“主进程不可用”而不是假装已发送 |
| PR2 | hermes-agent HUD | `electron/hud-overlay.ts:1-60`、`hud-snap-shortcut.ts:1-60`、`hud-hyprland.ts:1-45`：alwaysOnTop 只是通用请求；Hyprland 会平铺、COSMIC 丢 z-order，需要 compositor 适配；全局快捷键是“按下触发”，非按住跟随 | 浮窗置顶是**平台能力**，必须探测、降级并提示；快捷键注册失败要可解释；提供等价入口（托盘/菜单） | 不能承诺“永远置顶”；Wayland 下需实测，不能只按 X11 设计 |
| PR3 | **qwen-code desktop**（Tauri 2） | sidecar：`packages/desktop/src-tauri/src/runtime.rs:17-21` 启动超时 45s、健康重试 100ms、请求超时 2s、失败输出上限 16KiB；`:69-101` 自建进程组；`:143-157` Windows `CREATE_NO_WINDOW`；`main.rs:166-178` 单实例 + 6 个命令白名单；`:743-755` 300ms 窗口状态落盘；`tauri.conf.json` CSP `default-src 'self'`、capabilities 仅 `bootstrap`/`web-shell-external-url`；`capabilities/bootstrap.json` 只给 main 窗口 9 项权限（core:event listen/unlisten、core:window start-dragging、bootstrap-state、change-zoom、choose-workspace、install-update、open-logs、restart-runtime） | 进程组、就绪探测、崩溃输出截断、按窗口 capability、bootstrap origin 校验、关闭到后台 | **明确不抄**：`runtime.rs:130-134` 把 `token=` 放进 webview URL fragment；Kiana 的 sidecar 令牌只存在于 Rust 主进程，renderer 只走 Tauri IPC |
| PR4 | **opencode** desktop | 收件箱：`packages/app/src/shell/titlebar/inbox-list.stories.tsx:51-96,135-184,231,320-342` 按 needsAttention/recent/archived 分段，空态/加载/窄侧栏/短高度都有 story；审批：`session/requests/permission-machine.ts:1-9,25,55-100` 用 attempt 栅栏防迟到回复，`session-permission-dock.tsx:48-67,86-105` 完整参数**滚动而非截断**；键位：`shell/commands/keymap.ts:14-24,60-67,72-123,210-225` 全局/焦点层、`when`、IME/aria-modal 保护；通知：`shell/notifications/coordinator.ts:9,16-75,78-132`、`shell/notifications/focus-lock-machine.ts:32-72` 焦点锁 + `${kind}:${eventID}` 去重；i18n：`runtime/i18n/language.tsx:40-46,70-87,96-127` locale 与词典原子提交 | 收件箱的完整状态矩阵；审批响应的 attempt/迟到语义；完整 payload 不可截断；键位分层与冲突诊断；跨窗口 locale 原子切换 | opencode 是 Electron + Web Locks；桌面端多窗需 Tauri/OS 级替代，不能假设浏览器锁一定可用；renderer 权限还包含 media/audio，Kiana 不默认给 |
| PR5 | **ClaudeCode** 前端 | `src/components/VirtualMessageList.tsx:15,32-38,72-76,134-145,308-324,339,382-420,858-867` 虚拟化阈值/高度缓存/粘性 prompt/搜索跳转；`StructuredDiff.tsx:23-41,54-58,68-76,87-90` WeakMap 高亮缓存、窄宽跳过 split、按宽度缓存 4 个变体；`DesktopHandoff.tsx:21,71-99,110-134,136-160,186-191` handoff 状态机、版本门、跳转前 flush、失败页任意键关闭 | 长列表按对象缓存、搜索锚点、diff 窄宽退化、桌面 handoff 的版本门与 flush | `[existence-checked]` 行号来自审计；Claude Code 的“archive 前审批”只在 Manual 模式成立，不能概括为通用行为 |
| PR6 | **codex** app-server | `codex-rs/app-server-protocol/src/protocol/common.rs:132-208,214-300` 序列化范围、request id 类型；`src/export.rs:1-60` 导出 TS/JSON schema 并标 GENERATED；`src/experimental_api.rs:4-31` 实验能力门 | 协议 schema 自动生成、实验能力显式协商、request id 同时支持 string/int、按资源序列化范围 | 它明确“不是严格 JSON-RPC 2.0”，不能按 JSON-RPC 规范补字段；Kiana 用统一 envelope + kiana-json |
| PR7 | **goose** desktop | `ui/desktop/src/i18n/index.ts:1-80` locale 探测顺序与中文变体归一（zh/zh-CN/zh-Hans→zh-CN，zh-Hant/zh-TW/zh-HK→zh-TW）；`components/SessionIndicators.tsx` 只按优先级渲染**一个**主指示器（error > streaming > unread） | 中文 locale 归一化；状态指示器不要同时堆多个徽标，主指示器 + 详情列表 | 纠正：SessionIndicators 不是“并列显示全部状态”；桌面端需要自己的“主状态 + 计数”模型 |
| PR8 | **Tauri 2 多窗口能力** | `qwen-code/packages/desktop/src-tauri/capabilities/*.json` 的 `windows: ["main"]` 与按窗口挂载插件权限，证明 Tauri 2 支持按窗口 capability 的配置形态 | 主窗、迷你窗、设置窗各用独立 capability 文件；最小权限 | 多窗口同时存活、Windows/macOS/Linux 差异未在本仓验证；§13 记为风险，S6 先做 spike |
| PR9 | **dots/Grok 类常驻助手** | 产品行为观察：浮层式常驻、随时唤起、单一助手人格 | 只借鉴“常驻入口 + 单一助手体感”的原则 | `[unverified]` 未取得可引用的一手来源；不引用具体尺寸、快捷键、动画或“永不打断”等说法。机制证据以 PR1/PR2 为准 |

### 3.1 对桌面端的净结论

1. **常驻助手的关键不是窗口多，而是“捕获—转发—对账”。** 迷你窗不持有连接与权威状态；提交超时必须显示 UNKNOWN，并用迟到结果对账（PR1）。
2. **平台差异要在设计里承认。** 置顶、全局热键、托盘、系统通知都不是跨平台等价能力；失败必须可见并可降级（PR2/PR3）。
3. **审批与收件箱的成熟做法是“完整可达 + 迟到防护 + 焦点锁”。** 不截断 payload，不覆盖他端决定，不重复通知（PR4）。
4. **长列表、diff、i18n 是可测量的工程问题。** 虚拟化、缓存、locale 原子切换必须有预算与测试，而不是后期优化（PR5/PR7）。
5. **协议 schema 与能力门要生成化。** 桌面与 TUI 各自手写解析必然漂移（PR6）。

### 3.2 引用纠正（与 checks 对齐）

- qwen-code：桌面主窗同时挂载 `bootstrap` 与 `web-shell-external-url` 两个 capability；且确实把 token 放进 URL fragment。Kiana 只借其生命周期与权限形状，不借 token 传递。
- opencode：Web 端 renderer 权限还包含 media/audio；恢复对话框按状态给 3 个动作，不是固定 4 个。本文只借其审批/收件箱/键位机制。
- goose：SessionIndicators 只渲染一个主指示器；不能写成“多状态并列”。
- ClaudeCode：审批后归档只在 Manual 模式；不能写成所有模式通用。
- A2UI/ag-ui：只有 RUN_STARTED/FINISHED 携带 threadId/runId，schema 中没有通用 seq；Kiana 的 seq/watermark 必须自建（R99）。

## 4 研究证据

**先声明证据强度。** 桌面 Work 交互没有直接的人机交互对照实验；以下论文研究的是中断、通知、多 Agent 可靠性与跨 Agent 交接，属于**机制级间接证据**。除标注外均转引模块 30 §4，本文未再次打开论文原文的条目标为 `[转引]`；数字与标题按转引保留，未独立复核的结论标 `[unverified]`。转引中无法定位原文的条目（Altmann & Trafton 2004、JAMIA 自动化偏倚综述）已删除，见 §14.4。

### 4.1 支持本设计的证据

| 证据 | 关键结论与数字 | 对桌面的含义 |
|---|---|---|
| Horvitz et al., CHI '99，DOI 10.1145/302979.303030，pp.159-166 `[转引]` | 中断有可计算的成本；系统应按预期收益决定何时打断 | 默认安静、按断点汇总；Active/Immediate 需有预算（D4） |
| Mark, Gudith & Klocke, CHI '08 `[转引]` | 邮件批处理实验：回复长度 31.49/29.17/30.16 等；B 与 D 条件差异 p<.15（按原文转引，属弱证据）。**不存在“23 分钟”这一数字**（已纠正） | 支持“收件箱批处理 + 断点汇总”，不支持“通知越少越好”的绝对化 |
| Fitz et al., Computers in Human Behavior 101 (2019) 84-94，DOI 10.1016/j.chb.2019.07.016 `[转引]` | n=237，每天 3 次通知限制；压力下降，但效益有限 | 通知预算是减压工具，不是效率承诺；需可关闭、可按 Work 静音 |
| Bansal et al., arXiv:2006.14779 `[转引]` | 解释会提高用户对 AI 的过度依赖，即使解释错误 | 审批详情越完整，越要防止“看一眼就批”；安全默认焦点 + 二次确认 |
| MAST, arXiv:2503.13657 `[转引]` | 1,642 条 trace、7 个框架、14 类失败模式；失败分布 44.2/32.3/23.5% | Sub-PM/Worker 树与回执必须可见；失败不能藏在“进行中”里（D3/D10） |
| Scaling Agent Systems, arXiv:2512.08296 v3 `[转引]` | 260 个配置、6 个基准；R²=0.373/0.413；相对收益 +80.8% 到 −70.0% | 多 Agent 收益高度依赖任务；桌面不承诺“开更多 Worker 更快”，只显示有界树与协调成本 |
| The Complexity Trap, arXiv:2508.21433 `[转引]` | 减少旧工具观察可降噪；但不能推出“只给摘要、隐藏最新失败”更好 | CompileReport 只给元数据；最新失败与 partial 必须可见（R9） |
| Semantic Context Handoff, arXiv:2611.24357 `[转引，自报]` | Pass@1 80.0→86.9；token −43%；wall-clock −41%（作者自报） | 支持结构化 handoff 包；但只能作为假设，不作为已证实结论 |
| TRACE, arXiv:2609.33517 `[转引]` | VIA 92.6–98.3%、IIR 98.4–99.5%、CUPMem 3.99× tokens | 支持事实/证据版本化与“适用版本”展示；也提醒成本 |
| ImpossibleBench, arXiv:2510.20270 `[转引]` | 某设置下 54%→9% | 支持把“未验证/无法完成”显式呈现，禁止把未完成伪装成完成 |

### 4.2 反面证据与限制（必须正视）

1. **过度依赖。** Bansal 的结论直接反驳“展示更多解释就更安全”。审批中心越完整，越可能让用户产生“我已经审过了”的错觉。应对：安全默认焦点在拒绝/暂停；允许必须显式；批量只拒绝；高风险操作要求第二次确认；记录决策来源与时延。
2. **中断研究的 external validity。** Mark 的实验对象是知识工作者处理邮件，不是桌面 Agent；Fitz 的效应主要是压力而非产出；不能把“批处理邮件”直接外推为“所有 Work 通知都应延迟”。应对：只把证据用于“默认安静、断点汇总”，具体阈值靠 §12 的可用性实验。
3. **恢复线索的边界。** 短时提示线索对任务恢复的帮助随间隔衰减，而 Work 的交接可能跨越数小时；本模块未能定位可核查的一手文献，此条只作机制假设。应对：handoff 视图必须自带完整上下文（目标、阶段、义务、事实版本、预算），不依赖短时提示。
4. **自动化偏倚证据来自临床。** 审批自动化偏倚的定量证据主要来自临床决策支持，不能当作 Agent 审批的定量证明；原转引的合并效应量无法定位，已删除，本文不引用外部数字。应对：把“误批率”作为本地评测指标（§12.1），用自测数据说话。
5. **多 Agent 证据总体偏冷。** MAST、Scaling Agent Systems、Agentless（arXiv:2407.01489；96/300=32.00%，$0.70）都提示复杂编排不必然更好。应对：桌面把“更多 Worker/Sub-PM”呈现为有界、可解释的树，不把规模当卖点。
6. **交接论文是自报结果。** Semantic Context Handoff 的收益未经独立复现；只能支持“值得做结构化交接”，不能支持具体百分比承诺。
7. **通知减少可能掩盖阻塞项。** 文献支持减少打断，但也意味着 `blocking` 审批可能被埋。应对：`blocking=true` 且属于审批/不可逆风险的请求永远至少 Active；Immediate 只给安全或不可逆后果。
8. **直接证据缺口。** 验收三态、预算账本、事实保鲜、迷你浮窗、托盘、全局热键均无直接 HCI 对照研究；本文按机制与产品惯例设计，必须在 §12 用可用性实验补齐，不能宣称“已证明”。

### 4.3 净结论

证据支持四条桌面原则：**默认安静、按断点汇总、审批显式且安全默认、未知/未验证可见**；同时警告：**信息越全越要防止过度依赖，结构越复杂越要证明收益**。因此本文把“少打扰”与“可审计的显式确认”同时作为硬要求，把规模与富媒体当作可降级能力。

## 5 设计决策

格式：每条含 **决策 / 理由 / 依据 / 反面证据与应对 / 被否决的备选**。R 指 `ui-contract.md` §3 的规则，M 指 §5 的裁决，WP 指协议工作包。D3 是强制的对象全表。

### D1 信息架构与默认视图

**决策。** 五个一级路由：Portfolio（`/work`）、Work 工作台（`/work/:uid`）、收件箱（`/inbox`）、审批中心（`/approvals`）、设置（`/settings`）。默认路由是“最近焦点 Work 的工作台”；无焦点时显示“新建或打开 Work”的空态。工作台默认单列：顶部 `WorkHeaderV2` 四层状态条 + `ProfilePin`（id@rev#hash，漂移时给入口）→ 对话时间线 → composer；右侧 Lens 默认收起，`⌘L` 或点击状态条展开为页签（概览 / 计划与合同 / Worker / 回执 / 事实与上下文 / 预算 / 治理 / 调试）；治理页内按子域切换 Profile、工作区、集成、记忆、恢复、审计、模型、连接器、调度与 Portfolio。Simple 模式只显示对话、四层状态、收件箱与审批徽标；Work 模式增加 Portfolio、Lens、审批中心、预算与调试。Simple/Work 是显式偏好，在设置或标题栏切换；不按使用行为自动升级，首次创建 Work 时只提示一次。断点：≥1440 三栏（导航 + 主列 + 固定 Lens），1024–1439 两栏（Lens 变抽屉），<1024 单列 + sheet；建议最小 960×600，更小仍可用但提示。

**理由。** 用户要的体感是“一直在和同一个助手说话”（L7）；首屏做成看板就把 Work 变成任务管理器。但 Work 状态必须随时可见，否则 Simple 模式会退化为普通聊天，违背 L19“有入口不等于能用”。

**依据。** 想法总览 L7/L14/L19；`audit-desktop.md` §4 的 IA 结论（Portfolio/Work/Conversation/Settings，1440/1024/<1024 三档）；PR1 单窗主路径；PR4 收件箱分段。

**反面证据与应对。** 收起 Lens 会让新用户不知道 Work 存在；应对：四层状态条常驻、首次创建 Work 后提示一次“工作台可展开”、Simple 模式仍显示阻塞审批计数。宽屏三栏阅读宽度过大；主列上限 880px，余量给 Lens。

**被否决的备选。** ① 首屏 Portfolio 仪表盘：违背“一个助手”体感；② 每个 Work 独立窗口：上下文与审批碎片化；③ 所有对象铺在一页：无法渐进披露，窄窗不可用。

### D2 常驻对话与 Work 状态共存

**决策。** 一个客户端只有一条主对话时间线；切换 Work 只切 `focus` 与 Lens，不新建会话、不清空 scrollback。时间线中消息以 `work_uid` 弱标注，非当前 Work 的消息折叠为“其他 Work 上下文”分隔条，可点击跳转。composer 始终发往当前焦点 Work；发送请求携带 `expected_focus_epoch` 与 `idempotency_key`，由服务端 CAS。租约已失效时命令失败并提示“焦点已被他端接管”，不本地二次确认、不静默改投；草稿保留可重发。Work 关闭/归档不删除对话；决策、回执、审批以卡片插入时间线，但卡片是 Lens 投影，不落成聊天消息（R8）。

**理由。** L14 要求“体感仍是一个对话”；03/04 要求焦点可显式切换，且派生视图不得回写。

**依据。** L14、L7；模块 30 D2；R8（派生视图禁止写回）、R96（pin 不等于 focus）、M11/M27（focus 与 pin、preselect 分离）。

**反面证据与应对。** 单时间线混多 Work 可能造成混淆或越权可见；应对：视觉分隔、composer 目标 chip 常显、发送失败保留草稿、无权限的 Work 消息与卡片根本不进入客户端快照（服务端过滤，R51）。

**被否决的备选。** ① 每个 Work 独立聊天窗：碎片化且违背单助手体感；② 切换即新建 session：丢失连续上下文；③ 时间线只显示当前 Work：用户看不到刚发生的跨 Work 阻塞。

### D3 对象呈现：15 类高频前台对象

共同规则：默认形态最多两行，展开是用户动作；所有卡片显示 `as_of_seq` / `revision`（R102）；操作只列契约允许项；客户端不提供派生视图写回；`Unknown`、`Unverified`、`NeedsReview`、`Expired` 各有独立词与符号，不并入“其他”。本表只覆盖桌面高频对象，不构成 §1 全覆盖；其余对象由 D3.1 矩阵登记。

| 对象 | 默认形态 | 展开形态 | 操作 | 来源 R/D |
|---|---|---|---|---|
| 四层完成状态（header + last_receipt + verdict 组合；不新增协议类型） | 顶部一行四段：Run 终态（Success/Failed/TimedOut/Cancelled/Interrupted）· ReceiptStatus · Verdict/GateOutcome · Work lifecycle；不一致时并列而非取最高 | 四层详情卡：每层时间、来源、缺失原因；冲突显示“四层不一致”并给证据入口 | 展开、复制摘要、跳证据（只读） | R1/R2/R11/R65/R70；02/07/16；D10 |
| PM 决策（`DecisionNode`/`DecisionState`） | 时间线卡片一行：决策摘要 + Proposed/Ready/Executing/Done/NeedsReview/Superseded/Abandoned + 所依据事实的最低 Confidence | 理由、备选、依据事实及 FactVersion、影响的义务、证据句柄；NeedsReview 显示解释与复核入口 | 打开、请求复核、加注释、复制链接；不改写决策 | R56/R57（R55 管事实、非决策）；13 D8 |
| 回执（`Receipt` 投影；`receipt_id` 引用） | 一行：ReceiptStatus（Completed/Partial/Failed/Cancelled/Interrupted）+ ConclusionKind + 作者 + 时间；失败永不折叠 | 抽屉：12 字段摘要、改动/命令、证据列表、unknowns/limitations、失败原因与重试条件；Verdict/GateOutcome 另段显示 | 打开证据、复制、按策略重试；不展示为“验收通过” | R9/R65/R70；15 L552-586；D10 |
| 证据（`EvidenceManifest`/`EvidenceRecord`；句柄四态） | 回执内 chip：Available/Moved/Stale/Missing + CaptureStatus（Captured/NotCaptured/CaptureFailed）+ 短 sha256 | 沙箱预览（文本/diff/图片/PDF）、元数据、workspace revision/适用版本、LegacyEvidence 标 Unverifiable；Missing 给原因与重建路径 | 打开、复制 sha、jail 内定位、re-probe（只刷新展示，不改判定） | R66–R68；15；证据判定 ≠ 验收决定 |
| 事实与 `needs_review`（`FactVersion`/`FactState`） | 事实徽标 Current/Historical/Unknown + Confidence + 版本；UnknownReason 独立；needs_review 独立黄标 | 18 字段中展示来源、FactKind（Observed/Derived/Assumed）、未知原因、冲突事实、依赖它的决策与回执、适用版本；ClaimKind 仅在 claim 投影中显示 | 打开来源、请求复核、复制；不手工改事实 | R55–R58、R102；13 L459-504 |
| 验收（`Verdict`/`GateOutcome`/`AcceptanceDecision`） | 底部验收条：建议 Passed/Failed/Unverified + GateOutcome（Accept/Reject/StaySubmitted/Superseded/NeedsManualReconciliation）+ TTL（7d/24h/72h）+ 待决标记 | 验收摘要、24 个 ReasonCode、证据、`AcceptanceKey`、绑定对象、`UserAcceptedUnverified` 的风险说明与适用条件 | 提交验收（gate 判定）/ 请求重验 / 用户接受未验证（仅 Unverified，二次确认）/ 关闭或人工对账；全部带 `AcceptanceKey` CAS；客户端无 Accept/Reject 直写 | R2/R11/R71–R72；16；§2.5 |
| 收件箱（`InboxItem`，含 read-ack） | 标题栏徽标 + 下拉列表：kind 图标、Work、标题、时间、unread | 详情与跳转；Receipt/Failure/NeedsUser/Approval 四类分色；跨端同 `dedup_key`；已读回执仅属 InboxItem | open、标记已读（inbox ack）、忽略（仅本地 prefs）；不内联批准；不把通知的 Seen/Dismissed/Acted 写进 InboxItem | R93–R95、M1/M29；03/27 |
| ReturnView（`ReturnView`） | 切回 Work 时顶部一条：回执 + 未完成项 + 环境差异 + 未决事实；零 model/token，不写“离开了 2h，3 件事发生”这类计数摘要 | 四段展开：最近回执（receipt_id）、未完成义务、工作区/环境变化、未决事实与 UnknownReason；候选 Work 只作预览，不自动切 | 续跑（恢复焦点）/ 查看全部（只读跳转）/ 忽略（本地，不上行）；改道/关闭不属于 ReturnView | 03 L315、D5/D8；M27；§6.4 |
| 交接包（`HandoffPacket`；04 D6 唯一定义） | 需要接手时 banner + “60 秒判断”入口 | 一分钟视图固定五段：状态/严重度、摘要、待办、风险、下一步；其余字段（done/not_done/unknowns/do_nothing/evidence/assumptions/source_version）可展开到证据与适用版本 | 接手、拒绝接手、请求澄清；接手走租约 CAS | 04 D6；R21；07/13 |
| 审批卡（`ApprovalRequest`） | 行内卡片：动作摘要 + 风险级 + TTL 倒计时 + `blocking` 标记 | 审批中心双栏：完整 payload（可滚动不截断）、16 字段 binding、SecretUse/TrustLabel、历史决定 | AllowOnce / AllowAlways（StandingGrant 范围内）/ Reject / 查看绑定 / 暂停 Work（`run.pause`）；批量仅 Reject；`decision_seq` CAS；过期只读 | R76–R80、M2/M24；19 |
| 记忆（候选 + `MemoryEntryV2`） | 候选一行“候选：…”，与正式事实视觉隔离；正式记忆显示 Trust/Status/Applicability/Validity + 来源版本 | 内容、来源、作用域、冲突、过期、Tombstone 状态；Quarantined 独立 | Promote / Discard / 查看来源；纠正、软删/硬删/forget、抑制、回收站、批准与删除报告按 R84–R85 放在治理页 | R84–R85、M15；17 |
| 预算（`BudgetSnapshot`/`BudgetBlocked`） | 标题栏徽标：effective_remaining（最紧祖先上限）+ 告警带（0.5/0.8）+ 预算降级档位 0–6；显示 `BudgetBlocked` 原因；不使用自造 OK/Warn/Blocked 状态 | 分层：四个合法动作及后果（TopUpTemporary/TopUpPermanent 需确认并记录来源、AcceptPartial 明确导致 Unverified、Wait 稍后重试）、预计剩余、祖先最紧值、15% 验证预留、Reservation 剩余 TTL（120s）与 Settled/Released | TopUpTemporary / TopUpPermanent / AcceptPartial / Wait（均需确认并展示后果）；查看阻塞证据；暂停 Work 走 `run.pause`，不属预算动作 | R44–R49；11 |
| 上下文（`CompiledRequest`/`CompileReport`） | 调试页一行：tokens、裁剪数、attestation 状态、压缩级别；ScopeStatus 独立徽标 | 元数据：来源清单、丢弃原因、预算、版本；压缩 L0–L3 与 10% 迟滞、pins 永不裁剪、WorkerReceipt 语义槽 ≤2000 tokens；不含正文，不触发模型 | 复制、导出诊断元数据、context_expand（2 次/轮、≤8k，走 work.command） | R50–R54；12；D14 |
| Sub-PM 树 | 概览页折叠：“2 Sub-PM · 7 Worker · 1 失败” | 有界树（最多一层 Sub-PM）：节点状态、预算、权限收窄、回执链接；子 Work 不进焦点候选 | 打开子 Work、看回执；不切焦点 | R21、M8；模块 05/07/28 |
| 通知（`NotificationRecord`/`AckFact`） | 系统通知 / 应用内 toast 一行；同 `dedup_key` 合并计数；只显示白名单字段 | 详情 + 来源卡片 + 打开；投递状态与 ack 分开；progress 合并 30s/5min 且 ≤20 条，非 progress 不合并 | Open（外部仅此一种）；ack：Seen / Dismissed / Acted（三值，first-wins）；不写 InboxItem.read-ack/ReadReceipt | R93–R95、R94；27；M29 |

**D3 的补充规则。** ① 同一对象在收件箱、时间线、Lens 中必须复用同一组件与文案键，只是密度不同。② 卡片操作受状态机约束：`Expired`/`Invalidated` 的审批只读，`Superseded` 的决策不可再批，`Stale`/`Missing` 的证据只影响 Verdict 与验收条提示（交 16 判 Unverified），客户端不自行阻断。③ 富媒体预览一律在沙箱 iframe/受限协议中渲染，禁用脚本与外部网络。④ 这 15 类是高频子集，不构成 §1 全覆盖；其余对象在 D3.1 矩阵逐项登记，跨端差异登记在 §9。

**决策。** 把上表作为桌面高频对象的渲染契约：每行按表实现，默认折叠、展开按表；任何对象不得用自由 Markdown 卡片替代，不得新增契约外操作。§1 其余对象按 D3.1 登记入口或未接入，不以本表宣称全覆盖。

**理由。** 用户需要在同一处看到“决策、回执、事实、预算、验收”的真实关系；若只做对话 + 审批，失败、过期事实与预算阻塞会消失，重演“有入口就算能用”的错误（L19）。

**依据。** `ui-contract.md` §1 对象表与 R102（每面板显示来源版本）；模块 30 D3 仅作呈现对照，对象名、枚举与操作以契约为准；R9/R11/R55–R58 的可见性要求。

**反面证据与应对。** 15 类对象同时存在会造成认知过载；应对：默认两行、按 Work 阶段渐进披露、Lens 分页、D3.1 矩阵逐行核对防止漏项。卡片可能展示过期值；应对：所有卡片带 `as_of_seq/revision`，过期动作禁用并给刷新入口。

**被否决的备选。** ① 只做“对话 + 审批”最小集：隐藏失败与事实，违背 L19；② 用通用 Markdown 卡片自由渲染：无字段、无 CAS、无审计；③ 每个模块自带一套卡片：语义与文案必然分叉。

**D3.1 §1 对象 × 入口矩阵（补齐声明）。** 本表逐项登记 `ui-contract.md` §1 的对象族；任何新对象先加行，未实现行按 D15 的“未接入 + 阶段 + 文档链接”显示，不得造空按钮（M28）。阶段指 §11.2。

| §1 位置 | 对象（契约名） | 桌面入口 | 阶段 | 只读快照 / CLI | 未接入登记 |
|---|---|---|---|---|---|
| §1.2 Work/焦点/注意力 | `WorkHeaderV2`（tenant/owner/visibility/identity_event_seq/principal）、Work lifecycle、`RunRecord`、`FocusResolution`/`FocusMarkerV2`/`FocusCandidate`、`ReturnView`、`InboxItem`、`AttentionRequest`/`AttentionKind`/`AskClass`/`AttentionStatus`、`HandoffPacket`、`ReadReceipt`、`WorkScopeHeader`/`ViewerAccess`、`Principal`/`Tenant`/`IdentityLink`/`InstallIdentity` | Header 四层 + ProfilePin；焦点横幅/修复卡；收件箱；ReturnView；注意力卡；handoff 卡；身份字段只读 | S1–S4 | snapshot/delta；`/work show`、`/focus`、inbox 列表 | 转移 owner、可见性切换、多主体登录（v1 单安装主体，M19）；ReadReceipt 只展示，不派生 InboxItem/通知 ack（M29） |
| §1.3 目标/合同/计划 | `ContractRef`、`AcceptanceCriterion`、`CriterionOutcome`、`Assumption`、`ClarificationRequest`、`ContractApproval`、`ChangeRequest`、`ContractDriftEvent`、`TerminationConditions`、`PlanTaskState`、`PlanDocument`/`PlanGraph`/`PlanView`/`PlanNodeView`/`ProgressView`、`EvidenceRef`、`AcceptanceBinding`、`ImpactReport`、`SubPlanProjection` | D3.2 计划与合同面板；澄清卡；diff 与漂移横幅；SubPlanProjection 按审计权限下钻 | S3 | `/contract show|diff`、`/plan show`；`work.command(plan.approve|plan.reject|contract.approve)` | 无读模型时整面板显示“未接入（06/S3）”，不给可点批准 |
| §1.4 委派/Worker/Profile | Work tree、`ChildState`/`CloseReason`、`DelegationEnvelope`、`GateDecision`、`PlanBoard`、交付物表、`ProgressBoard`、`WorkReceipt`、`ClaimKind`、`Admission`/`Revoke`、`WorkerPhase`、`WorkerReceipt`、`Claim`、`ArtifactRef`、`PartialInfo`、`StartManifest`、`ProfilePin`/`ProfileLifecycle`/`ResolutionReport`/`ProfileDrift`、`CapabilityDescriptor`、`WorkRequestV2`/`WorkResultV2`、A2A 映射 | Worker/Sub-PM 树、回执抽屉；治理页 Profile 子页（pin id@rev#hash、why、diff、Deprecated/Retired + allow_deprecated、P0–P3 漂移与 reapproval）；A2A 远端映射只读（结果不自动 Accepted） | S3/S4 | `/profile show|why|diff`、`/worker tree`；`profile.pin` | A2A 远端控制、Profile 切换写操作（S4 前 CLI 只读） |
| §1.5 调度 | `PriorityBand`、`SchedulerView`、`WorkSchedulingRef`、`Occurrence`/`OccurrenceState`、`AdmissionDecision`/`RejectReason`/`DegradeAction`、`EtaBucket`、`LaunchGrant`、`QueueTicket`、`PauseRequest`/`PauseRef`/`PauseReason`、`TriggerAction`、重叠策略、`SchedulerDecisionRecord` | 调度只读页（队列、EtaBucket、AdmissionDecision/RejectReason、DegradeAction）；header 的 pause/resume 控件 | S4 | `/scheduler status|explain`；`run.pause`/`run.resume` | TriggerAction 配置、SchedulerDecisionRecord 详情只在 CLI；桌面不编辑触发规则 |
| §1.6 预算/上下文/事实/工作区 | `BudgetSnapshot`/`Reservation`/`Alert`/`BudgetBlocked`；`CompiledRequest`/`CompileReport`/压缩；`FactVersion`/`FactState`/`FactEdge`/`ClaimKind`；`WorkspaceRevision`/`RevisionStamp`/`RootSet`/`Coverage`/`RevisionObservation`/`SearchScope`/`IsolationTier`/`EnvironmentIdentity`/`NetworkPolicy`/secret 占位/`SetupPhase`/`WorkspaceLease`/`WriterToken`/`MergeOutcome`/`ArtifactManifest`/`ReleaseDisposition`/`BindingScope`/`BindingMismatch`/`WorkspaceChangeEvent` | 预算条；事实与上下文页；治理页工作区子页（revision、coverage、IsolationTier L0–L4、NetworkPolicy None/ProxyOnly/Full、EnvironmentIdentity、lease/writer token 只读、MergeOutcome、BindingMismatch 横幅） | S4 | `env status`、`/workspace bind|lease|merge|re-probe`、`/budget` | secret 值永不显示，只显示占位与上次轮换；`ReleaseDisposition` 只读；绑定/合并写操作 CLI 先行 |
| §1.7 回执/证据/验收/集成 | `Receipt`/`EvidenceId`/`EvidenceManifest`/`EvidenceRecord`/locator/`WorkspaceFingerprint`/`EvidenceVerdict`/`ReceiptVerdict`/保留导出、`AcceptanceKey`/`Verdict`/`GateOutcome`/`AcceptanceDecision`/`UserAcceptedUnverified`/`AcceptanceSnapshot`/`ComposedCandidate`/`MemberBinding`/`Finding`/`VerifyRunReceipt`/`CompositeManifest`/`CompositeRecord`/`tested_sha`/`accepted_sha`/`Conflict`/`SemanticStatus`/`ProvenanceEntry`/`RepairRequest`/`IntegrationOutcome` | 回执与证据抽屉；验收条；治理页集成子页（status/show/retry/explain/cancel/landing；CompositeRecord 11 态与 tested_sha/accepted_sha 差异；Conflict 三分类） | S3/S4 | `/receipt`、`/evidence`、`/integration status|show|retry|explain|cancel|landing` | 证据 GC/批量导出仅 CLI；landing 在 S4 先只读展示，写操作 CLI 先行 |
| §1.8 信任/审批/恢复 | 信任：`TrustLabel`/`SourceEnvelope`/`RenderedSection`/`CapabilityEnvelope`/`RuleOfTwo`/`McpServerPolicy`/`EgressVerdict`/`UserGrant`/`TaintSet`/`DeclassifyGrant`/degraded 提示；审批：`ApprovalBinding`/`ApprovalRequest`/`ApprovalDecision`/`ApprovalStatus`/`StandingGrant`/`PermissionProfile`/`PolicySnapshot`；恢复：`RecoveryFacts`/`Trigger`/`Plan`/`Action`/`SourceConflict`/`EffectClass`/`ExecutionKey`/`Fact`/`ErrorClass`/`RetryBudget`/`RecoveryProposal`/`RecoveryDecision`/`Report`/`LateResultArchived`/`DeadLetter`/`WorkContextCheckpointV3` | 审批卡与审批中心；恢复卡（ProposalAction 9 动作、DeadLetter 列表、三个 NeedsManualReconciliation 命名空间分开）；TrustLabel/Egress Ask 内嵌审批 | S4 | `/recovery status|decide`；`/trust show` | DeclassifyGrant/UnsafeEnter 仅 CLI 二次确认；McpServerPolicy 编辑 S5；三个命名空间不合并（M9） |
| §1.9 记忆/审计/评测/存储 | `MemoryEntryV2`/`Candidate`/`Proposal`/`ConflictRecord`/`TombstoneV2`/`Grant`/`DeletionReport`；`AuditEvent`/`DecisionRecord`/`UsageRecord`/`AuditQuery`/`AuditPage`/`VerifyReport`/`WorkAuditBundleV1`/`AuditArchiveV2`/`SegmentManifest`/`Checkpoint`/`ReplayPlan`；`CapabilityEntry`/`EntryPoint`/`GateRecord`/`GateStatus`/`GateEvidence`/`EvalReport`/`ContrastVerdict`/`TrialStatus`/`StackInputs`/`RunIdentity`/`FlakeWaiver`；`StoreStamp`/`StampsFile`/`StoreState`/`MigrationPlan`/`RetentionStamp`/`GcPlan`/`QuotaPolicy`/`Watermark`/`QuotaDecision`/`BackupManifest`/`BackupObject`/`RepairRecord`/`StorageEvent` | 治理页记忆/审计/存储子页；审计页 15 字段、keyset 分页、verify/export、ReplayPlan 默认 allow_model_calls=false / allow_external_side_effects=false；存储页 GateStatus/pass^k、StoreStamp、QuotaWatermark、retention/backup | S4/S5 | `/audit`、`/storage`、`/eval` | 备份恢复与 compaction 仅 CLI；审计归档只读；评测不显示星级/排名 |
| §1.10 模型/通知/组合/连接器 | `ModelFingerprint`/`PinQuality`/`ModelCapabilityProfile`/`CapabilityClaim`/`FitDecision`；`NotificationRecord`/`DeliveryAttempt`/`DeliveryPlan`/`IntentKind`/`Endpoint`/`ChannelCapability`/`RecipientProjection`/`OutboundMessage`/`AckFact`/`AckWatermark`/`DeepLink`/`LinkResolution`/`AuditRecord`；`PortfolioSnapshot`/`WorkPortfolioNode`/`ReadGap`/`WorkRelation`/`ResourceClaim`/`ClaimWitness`/`OverlapVerdict`/`DependencyBinding`/`Eligibility`/`ConflictConstraintSet`/`PortfolioCommand`/`MergeRequest`/`MergePlan`/`SplitRequest`/`InheritanceSnapshot`；`ConnectorInstallation`/`CredentialRecord`/`DerivedCredential`/`SecretHandle`/`BindingSession`/`WorkGrant`/`CapabilityGrant`/`ConnectorHealth`/`ConnectorError`/`SubscriptionRecord`/`EffectJournalEntry`/`EffectClass`/`AttentionItem`/`ConnectorStatusProjection` | 治理页模型子页（fingerprint/FitDecision/漂移；不显示分数/星级/排名；Unknown fail-closed；旧 Run 标 Interrupted/Superseded）；通知；Portfolio 只读（pin overlay ≠ focus、ReadGap）；连接器子页（install/reauth/disconnect/revoke/kill switch、6 态与 11 类脱敏错误、BindingSession 600s PKCE、WorkGrant 1h/CapabilityGrant 24h、EffectJournalEntry 五 EffectClass、不可逆 effect 一次性绑定与人工对账、retry 与审计导出） | S4/S5 | `/model status`、`/portfolio list`、`/connector status|install|reauth|disconnect` | Portfolio merge/split/relation 写操作未启用；连接器安装 S5；凭证值永不出 host |

矩阵校验：脚本从 `ui-contract.md` §1 抽取对象名，与上表及未接入登记逐行比对；缺行或存在无后端来源的可点按钮即失败（§12.2）。

**D3.2 计划与合同面板（S3 交付）。** 计划是 Work 的核心对象，不能只留在 TUI。

- 同一次渲染只读同一 revision、同一 `graph_hash` 的 `PlanDocument` 与 `PlanGraph`（`PlanView` 只作投影）；二者不一致时整体只读并显示 `graph_stale`，不给批准按钮。
- Plan diff：节点/边/验收标准/预算/权限范围的增删改；默认折叠为摘要，展开到节点。
- 批准/拒绝走 `work.command(plan.approve|plan.reject)`，CAS 为 `expected_graph_rev + graph_hash`；冲突返回 `E_CONFLICT{current}` 并刷新，不本地合并。
- `ContractApproval` 展示合同版本、批准人/时间、绑定的 criteria；`ContractDriftEvent` 以横幅显示“合同已变化”，提供重看 diff 与重新批准，不自动沿用旧批准。
- `ClarificationRequest` 卡：1–3 个问题，每题 2–4 个选项 + 自由文本，必填 `default_action`；用户未答时显示默认动作与 `Assumption`，不把默认当已确认。
- 修订超过 8 次后才出现 `force-accept`（`max_revisions=8`）：二次确认 + 理由 + 审计，只由用户触发。
- 后端未提供 PlanDocument/PlanGraph 时显示“未接入（06/S3）+ 文档链接”，不显示可点的批准。

### D4 中断与注意力分级

**决策。** 桌面只消费 04 的 `AttentionRequest.delivery_level`，映射为：`Passive` = 标题栏计数；`Inbox` = 收件箱 + 不弹窗；`Active` = 应用内 toast（仅主窗前台时）；`Immediate` = 系统通知 + 托盘闪烁（仅 `blocking` 审批或不可逆风险）。本地展示节流（客户端偏好，非注意力预算）：Active+Immediate ≤6 次/小时/客户端；同一 Work 连续打断间隔 ≥90s。该阈值只作用于本地通知渠道，不落 ledger、不进协议、不改变 `DeliveryLevel`；审批/安全/失败类不受节流；服务端 `deadline`/`on_silence` 只作展示与默认动作；合并/免打扰交给 27 的合并与静默时段。进度类合并 30s/5min、上限 20 条（R95）。DND 与按 Work 静音只影响被动通道，`blocking` 审批仍至少 Active。所有系统通知只允许 Open（R94）。

**理由。** 文献支持默认安静与断点汇总，但“减少通知”会埋掉阻塞审批，因此必须保留一条最低可见通道。

**依据。** Horvitz CHI '99、Mark CHI '08、Fitz 2019（§4）；04 的 DeliveryLevel；R93–R95、M2/M30。

**反面证据与应对。** 预算可能把真正紧急的事项延后；应对：`blocking=true` 且审批/安全类绕过小时预算（但记录审计），Immediate 永不合并成摘要；用户可一键“全部标为已读”但不能“永久静音阻塞项”。

**被否决的备选。** ① 所有事件都走系统通知：违反证据且不可持续；② 完全静默只在收件箱：阻塞审批会被埋；③ 按事件类型固定通道：忽略 `blocking` 与 TTL。

### D5 焦点、切换与接管

**决策。** 单焦点：任一时刻只有一个 focused Work，ui 中所有“当前”语义都指向它。切换只由显式动作触发：Portfolio 点击、`⌘K` 选择器、`/work use <uid>`；深链只预选、不是切换（§7.1）；V1 **不做**自然语言自动切焦点。`⌘1..9` 切换本地 `recent_focus`（按 `focus.use` 成功顺序、最多 9 条、仅本地偏好、不上行），与 03 的服务端 `FocusCandidate` 是两个东西；`⌘K` 才展示服务端候选。焦点写者是 `owner_client_id + focus_epoch` 租约，TTL 10 分钟、60s 续约；该 TTL 是本模块的桌面策略，沿用 03 D8 的焦点单写者语义，不冒充 R25。四种租约互不相同：focus 租约、Work/交付物 claim、attention claim（04：60s/20s）、policy 租约。他端接管后，本地收到 `focus_changed{focus_epoch, owner_client_id, cause}` 并重取 snapshot；写命令失败时才返回 `Conflict{current}`，只读横幅由 FocusView.read_only 驱动。`view_pin`（前台面板、滚动位置、折叠状态）只存本地，不上行、不等于 focus（字段定义依 03 D8；R96 的 pin 指 Portfolio overlay，不是 view_pin）。子 Work 不进入焦点候选（R21）。

**理由。** 用户确实在多个任务间反复切换（L13），但切换必须可预期、可回退；自动切焦点会让用户“说着说着换了对象”。

**依据。** L13；03 D8（焦点单写者、focus_changed）；R21/R96；M11/M27；模块 30 D5。租约 TTL 的出处是 03 D8 + 本模块，不写成 R25。

**反面证据与应对。** 频繁手动切换增加操作成本；应对：`⌘K` 支持按 Work 名/最近活动/待办过滤，切换保留草稿与滚动位置，并用 ReturnView 给恢复线索。租约冲突可能变成“抢焦点”；应对：显示对方 `client_id` 与最近活动，接管需一次确认，被接管方立即降级为只读直到重新接管。

**被否决的备选。** ① 自然语言自动切焦点：V1 不可靠且不可审计；② 最后写入者获胜：并发下会丢用户意图；③ 多 Work 同时聚焦：与单焦点语义、审批与预算归属冲突。

### D6 多端同步与单写者

**决策。** 同步只走协议：首连/重连取 `ForegroundSnapshot{schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`（`focus` 必填 `FocusResolution` 对象，`None` 的唯一合法形状是 `{"resolution":"none"}`，不是 `null`；`work_views` 元素固定为 `WorkForegroundView` 的 11 字段）；随后消费 `ForegroundDelta{from_seq, to_seq, events[]}`。客户端维护 `last_seq`；发现空洞或 delta 超界（>500 事件或 >1MiB）时丢弃增量、重取 snapshot，**不本地补洞**。写操作按域单写者：焦点用租约 epoch；审批用 `decision_seq` CAS；验收用 `AcceptanceKey` CAS；注意力 claim 用 `claim_epoch`（60s 租约、20s 续约）；通知 ack first-wins。提交采用 read-your-writes：本地先显示 `held/syncing`，收到服务端回执 seq 后转 `committed`，失败显示 `failed` 并可重试；文案不得把 held 写成“已发送”。未知 `kind` 安全忽略但 watermark 继续前进；协议带 `schema_version`，不兼容时拒绝渲染并提示升级。所有协议 JSON 走 `kiana-json`（R99）。

**理由。** 双端同时在线是常态（§2.2 第 5 条）；没有单写者与水位，审批/验收会出现双决定。

**依据。** `ui-contract.md` §4 快照与 envelope；03 D8、04 D10、19、27；R76/R93/R99；WP21；模块 30 D12；PR4 的 attempt 栅栏与迟到回复处理。

**反面证据与应对。** snapshot+delta 实现复杂、断线期间事件可能缺失；应对：gap 必重取，delta 有硬上界，协议回放测试覆盖乱序/重复/截断。`held` 可能被用户误读为成功；应对：三态文案与图标独立，失败保留输入内容不丢草稿。

**被否决的备选。** ① 定时全量轮询：延迟高、浪费带宽；② 客户端本地合并事件：违反 R8 且易漂移；③ 多写者乐观合并：审批与验收不可接受。

### D7 窗口拓扑：主窗、迷你浮窗、托盘与热键

**决策。** ① 主窗唯一，单实例；建议尺寸 ≥960×600，记忆位置与最大化。② 迷你浮窗：默认全局热键 `Alt+Space`（可改），640×168、屏幕顶部约 22% 处；**不持有 sidecar 连接**，只做捕获与转发到主 renderer 的同一条提交路径；主进程不可用时显示“未发送”并把草稿留在本地（仅一条），主窗恢复后可重发。③ 托盘：显示/隐藏主窗、当前焦点 Work、收件箱计数、退出；**不含批准/拒绝**（R94）。④ 关闭按钮首次询问“最小化到托盘还是退出”，选择记忆；退出与关闭语义分开。⑤ 置顶是平台能力：启动时探测，失败时显示“当前桌面不支持置顶”，提供普通窗口模式；Wayland 不承诺。⑥ 全局热键注册失败必须显式提示并提供托盘/菜单等价入口。⑦ 系统通知只承载 DeliveryLevel 允许的内容，点击仅 Open 并预选。

**理由。** 常驻助手的最低成本入口是“随时唤起 + 捕获后转发”，而不是第二个客户端；平台差异必须承认。

**依据。** PR1（quick-entry 640×168、无独立连接、UNKNOWN 对账）、PR2（置顶/Hyprland/全局快捷键限制）、PR3（单实例、关闭到后台、按窗口 capability）；`audit-desktop.md` 多窗与通知结论。

**反面证据与应对。** 迷你窗容易变成“第二套状态”，导致提交重复；应对：只转发、用 `idempotency_key` 去重、主窗回显统一时间线。热键可能与其他应用冲突；应对：注册结果可诊断、可换键、可关闭。关闭到托盘可能让用户“以为退出了”；应对：首次询问、托盘常驻图标、退出菜单显式。

**被否决的备选。** ① 迷你窗自建连接：双写与状态漂移；② 每个窗口一个 sidecar：进程与令牌扩散；③ 默认强制关闭到托盘：违背用户预期；④ 通知内直接批准：违反 R94 与安全默认。

### D8 空态、错误、断线与恢复

**决策。** ① 空态五类，各有唯一主操作：无 Work（新建/导入）、无焦点（选择或新建）、收件箱空（说明何时会有）、审批空（说明 TTL 与来源）、证据空（缺失原因与重建）。② 错误统一结构化：协议唯一 `UiError` 八字段 `{state, reason, message_key, message_args, doc_url, trace_id, retry_after_ms, suggested_action}`（snake_case，由 Rust 类型生成，禁止手写第二套；`actions[]`/`severity` 只是按 `message_key` 渲染的客户端派生，不是协议字段）；禁止只弹“出错了”。③ 断线：常驻 banner“只读，最后同步 seq=N”，composer 禁用，显示重连倒计时；离线只读 V1，**不做本地排队写、不做本地重放**（R88）。④ sidecar 崩溃：主进程按进程组清理后重启，退避 250/500/1000ms 最多 3 次；仍失败则显示“宿主不可用”+ 查看日志 + 手动重启；stderr 脱敏后保留 8MiB×3。⑤ renderer 崩溃：重载后从 snapshot 重建，不恢复未提交的写。⑥ `OutcomeUnknown` 与 `NeedsManualReconciliation` 进入恢复卡（R82），不得自动重试成“成功”。恢复卡按 `RecoveryProposal` 展示 9 个动作：Resume、RetryStep、MarkExecuted、MarkNotExecutedAndRetry、Abandon、RestoreWorkspace、ReviewLateResult、Defer、Escalate；每个动作显示 `EffectJournalEntry` 状态与 `EffectClass`、重试预算及不可逆后果，`RestoreWorkspace` 必须二次确认。M9 的三个 `NeedsManualReconciliation` 命名空间（审批执行、集成 landing、外部副作用）分栏展示，不合并成一张“复核”卡。`DeadLetter` 列表可见并可导出；迟到结果归档为 `LateResultArchived`，只作历史。

**理由。** R9 要求最新失败/未知/partial 永不隐藏；断线时最危险的是让用户以为操作已生效。

**依据。** `audit-protocol.md` §3 的空态/结构化错误/断线要求；模块 30 D7；20 D8 与 M9；PR3 的 45s 就绪、100ms 健康重试、2s 请求超时、16KiB 失败输出；R82/R88。

**反面证据与应对。** 离线只读会降低可用性；应对：缓存快照仅用于浏览并显著标注 `as_of_seq`，恢复后自动重取而非合并。重启策略可能掩盖根因；应对：每次重启记录原因与次数，第三次失败停止并交给人。

**被否决的备选。** ① 离线写队列：与单写者、审批 CAS 冲突；② 静默自动重试写操作：可能重复副作用；③ 断线时继续显示“实时”徽标：误导。

### D9 审批中心与审批卡

**决策。** 审批中心为双栏：左队列按 `deadline_at`（服务端生成的绝对时间）升序、同刻按严重度排序；右详情按固定顺序显示 16 字段 `ApprovalBinding`、完整 payload（可滚动、不截断）、SecretUse 用途、TrustLabel、历史决定与 StandingGrant。**安全默认焦点在“拒绝”，不在允许**；允许一次 / 允许始终（StandingGrant 范围内）需显式点击，允许始终写明 scope 与 TTL，高风险类需二次确认（勾选“我已核对 scope 与目标”）；“暂停 Work”是独立动作（`run.pause`，见 D3 审批行），不是审批决定；pause/resume 在安全点执行，带 `expected_revision`/`expected_owner_epoch` CAS，工具执行中途禁止。TTL 默认 10 分钟（可配 1–60），倒计时基于服务端绝对截止时间并对本地时钟偏差做校正；到期转只读 `Expired`，需重新发起。批量只允许拒绝；任何决定都带 `decision_seq` CAS，落后于他端时显示“已由 <client> 决定”并刷新。契约 §2.5 的其余审批动作也在审批中心收口：edit args（改参即重新校验 binding，原审批失效）、revoke grant（立即生效）、FullAccess（强确认，不得默认）、wait（显示 TTL，超时 `Expired`）、restart（仅 Failed/OutcomeUnknown，重跑并记录）、subagent proof（只读，越权拒绝）、auto-review（仅策略允许，高风险禁用）、查看 violation（只读）；remember 即 AllowAlways→StandingGrant（TTL 上限、同 principal）。StandingGrant 按 `GrantEnvelope`（subject/scope/resource/TTL/principal/来源审批 id）分组展示，同一 principal 可撤销，禁止跨 principal 复用。通知、托盘、迷你窗只能 Open 并预选（R94）。九种 `ApprovalStatus` 各有独立文案，`Invalidated` 不可再批。

**理由。** 审批是风险最高的前台动作；完整信息与安全默认必须同时成立，批量能力只向“减少风险”的方向开放。

**依据。** R76–R80、M2/M24；PR4（完整参数滚动而非截断、attempt 栅栏防迟到回复）；Bansal 过度依赖（§4.2 第 1 条）与误批风险自测要求（§4.2 第 4 条）。

**反面证据与应对。** 完整 payload + 解释可能增强“已审”错觉；应对：安全默认、二次确认、显示不确定性与反证、记录决策时延并在审计中可查。TTL 倒计时可能迫使草率决定；应对：倒计时不制造红色闪烁，过期可重发，`blocking` 才升级。

**被否决的备选。** ① 一屏快速连批（除 Deny 外）：不可接受；② 低风险自动批准：V1 只允许显式 StandingGrant；③ 通知/托盘内批准：违反 R94；④ 用客户端时钟计算 TTL：时钟偏差会导致误判。

### D10 验收三态与事实保鲜

**决策。** 验收区永远并列显示 `Verdict` 三态 `Passed / Failed / Unverified` 与 `GateOutcome` 五值 `Accept / Reject / StaySubmitted / Superseded / NeedsManualReconciliation`，推荐项只做标记、不做默认按钮。`AcceptanceDecision`（含 24 个 `ReasonCode`，`Decider` 为 Gate / UserOverride / ManualReconciliation）由服务端在 gate、用户接受未验证或人工对账时产生，UI 不直接拼装；`Accepted` 是 Work 生命周期状态（L4），由 gate 写入，不是第四种 verdict，验收事实与 Work 生命周期分层显示（R1/R2）。用户侧只有五个操作：提交验收、证明/补充证据、重规划、关闭/人工对账、用户接受未验证；`UserAcceptedUnverified` 必须弹二次确认，列出未验证范围、`ReasonCode` 与风险。验收 TTL 按 R72（7d/24h/72h）由服务端计时，超时转人工对账，不自动通过。迟到结果只作历史记录，不改写已验收结论（R12）。事实以 `Current/Historical/Unknown` 徽标 + 版本展示；`needs_review` 事实若被决策引用，决策卡显示“依据已变化”；证据句柄 `Stale/Missing` 时验收条给出显式警告并要求确认已知晓，但不自动阻断（阻断策略由 16 决定）。四层状态在 header 中并列，任何一层缺失显示“未产生”，不推定为通过。

**理由。** R11 规定 Unverified 永不显示为 Passed；R55–R58 要求事实置信与复核可见；用户是唯一可做 `UserAcceptedUnverified` 的主体（R71）。

**依据。** R1/R2/R11/R12/R55–R58/R65/R71/R72；模块 13/15/16；MAST 与 ImpossibleBench（§4.1）。

**反面证据与应对。** 三态并列会增加决策负担；应对：每态一句人话解释 + 推荐理由 + 展开才看 ReasonCode。用户可能忽略过期事实直接接受；应对：验收 sheet 顶部固定“事实版本摘要”，存在 Unknown/Stale 时必须勾选确认。

**被否决的备选。** ① 测试通过即自动 Accept：违反 R2/R11；② 单一“完成”按钮：合并四层，违反 R1；③ 隐藏 Unverified：违反 R9/R11；④ 客户端本地写 Accepted：违反 R8。

### D11 可访问性与国际化

**决策。** ① 全键盘可达：所有卡片、Lens 页签、审批双栏、抽屉均有焦点顺序与快捷键；审批弹层 `role=alertdialog` + `aria-modal`，焦点陷阱，Esc 只关闭非破坏性层。② live region 分级：`assertive` 只用于 Immediate/阻塞错误，其余 `polite`，并在 500ms 内合并同类播报。③ 状态不只靠颜色：四层状态、证据四态、审批九态均有文字与图形符号，图标带可读标签。④ 支持 200% 缩放与 320px 等效窄宽重排、WCAG AA 对比度、减少动效偏好、可见焦点环。⑤ 首发语言 zh-CN 与 en；locale 优先级：显式设置 > 环境变量 > 系统 > en；`zh/zh-CN/zh-Hans` 归一为 zh-CN，`zh-Hant/zh-TW/zh-HK` 归一为 zh-TW（PR7）。⑥ 协议只传 `message_key + message_args` 与代码，不传成品句子；前端用类型化键、复数规则与 `Intl` 处理日期/数字/货币。⑦ locale 与词典原子切换，所有窗口同步，不混语言。⑧ CJK 路径不截断关键尾部，双向文本用 `dir=auto` 与隔离符。

**理由。** 可访问性与本地化是产品契约，不是后补；错误与状态若由服务端拼好句子，双端与多语言必然漂移。

**依据。** 模块 30 D8；`audit-desktop.md` 的 a11y 结论（alertdialog、live region 分级、axe + 手工 NVDA/Orca/VoiceOver）；PR4 的 locale 原子提交；PR7 的中文变体归一；R99。

**反面证据与应对。** live region 可能过度播报；应对：分级 + 合并 + 用户可关非关键播报。翻译变长会撑破布局；应对：伪本地化（+30%）截图测试与 CI 校验。屏幕阅读器对虚拟列表支持不一；应对：提供“关闭虚拟化”的调试开关与语义化列表备选。

**被否决的备选。** ① 上线后再补 a11y：返工成本高且违反契约；② renderer 自行拼接英文句子再翻译：键与参数丢失；③ 每窗口独立 locale：多窗语言漂移。

### D12 性能预算

**决策。** 以中端四核 + 集显为参考机，设硬预算：主窗可见 ≤1.5s（冷启动）、≤500ms（有快照缓存）；快照首屏渲染 ≤300ms（200 个 Work）；增量合并按 33ms 合帧，p95 帧 ≤16ms；输入到回显 ≤50ms；会话列表虚拟化阈值 200 条、每页 100 条；diff 文本 >2MiB 时只渲染摘要与“打开完整 diff”；图片预览单张 ≤20MiB、PDF ≤50 页按需；空闲 CPU ≤5%、常驻内存基线 ≤300MB；Lens 展开 ≤100ms。超预算时自动进入“精简模式”（关闭动画、缩略图与富预览）并提示原因。

**理由。** 桌面用户对卡顿的容忍度低于终端；长会话、大 diff、富媒体必须有上限，否则首屏与滚动不可用。

**依据。** PR5（虚拟化阈值、高度缓存、按宽度缓存 diff 变体、窄宽跳过 split）；模块 30 D9 的本地附加/首屏/合帧预算；`audit-desktop.md` 的性能门结论。

**反面证据与应对。** 低端机可能达不到；应对：预算按 p95 测量、提供精简模式、把“超预算”作为可观测事件而非静默降级。缓存可能占内存；应对：按对象 hash 缓存、LRU 上限、离开 Work 释放大预览。

**被否决的备选。** ① 不设预算、后期优化：不可验收；② 全量渲染消息与 diff：长会话必卡；③ 用动画掩盖加载：误导且增加开销。

### D13 本地优先与安全边界

**决策。** ① renderer 严格 CSP：`default-src 'self'; script-src 'self'; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`；不加载远程页面，Markdown 中的外部链接经确认后用系统浏览器打开。② Tauri 按窗口 capability：主窗、迷你窗、设置窗各自最小权限；IPC 命令白名单显式列出，禁止通配。③ sidecar 令牌只存在于 Rust 主进程，经 stdio 握手注入；**绝不进入 renderer、URL、fragment、日志**。④ sidecar 以独立进程组启动，退出时整组终止；stdio JSONL，单行上限 8MiB，超限断开。⑤ 预览与文件定位限制在 workspace jail；越界路径拒绝并给结构化错误。⑥ 深链 `kiana://w/{uid}/r/{run_id}?...` 只做校验、打开与预选，不执行命令、不携带秘密；长度与字符集受限，单实例转发。⑦ 更新包必须签名，支持回滚与 kill switch；⑧ 默认拒绝摄像头、麦克风、定位、剪贴板读取；秘密存 OS keychain。⑨ 本地只缓存快照与视图偏好（SQLite 或等价），不作为写依据；提供“清除本地数据”，清除不影响权威状态（M23）。⑩ 日志脱敏：token、密钥、用户路径按规则打码。

**理由。** 桌面把攻击面从终端扩大到 webview、深链、更新器与多窗口；任何一个缺口都能绕过 Work 的权限边界。

**依据。** PR3 的 CSP、capabilities、bootstrap origin 校验（并明确拒绝其 token-in-URL 做法）；PR2 的窗口能力差异；R101；`audit-desktop.md` 安全结论。

**反面证据与应对。** 严格 CSP 可能挡住合法功能；应对：按需加最小白名单并写测试，不用 `unsafe-eval`。本地缓存可能泄露敏感 Work；应对：按用户加密盘、保留上限、退出可清除、缓存不含审批 payload 正文。深链可被恶意构造；应对：签名/白名单来源、只预选、二次确认。

**被否决的备选。** ① 允许远程内容或 `unsafe-inline`：XSS 直接触达 IPC；② 令牌放 URL：会进历史与日志；③ 全量 IPC 权限：窗口被攻破即全失守；④ 自动打开外链：钓鱼与协议处理风险。

### D14 可观测性与 CompileReport 调试视图

**决策。** 设置中提供只读“诊断”页：连接状态、`last_seq/watermark`、sidecar 重启次数与原因、最近结构化错误（含 trace_id）、性能标记、CompileReport 元数据（token 数、来源清单、裁剪原因、预算、版本），以及当前所有面板的 `source_version`（R102）。诊断导出必须由用户点击，导出前展示将包含的字段；默认不含对话正文、证据内容、审批 payload。遥测默认关闭，开启需显式同意且可分类关闭。

**理由。** “为什么停/为什么慢/为什么上下文里没有这条”必须能自证；同时不能把调试做成泄密通道。

**依据。** R52（CompileReport 仅元数据）、R102（每面板显示来源版本）；`audit-desktop.md` 的可观测性结论；模块 30 的 trace_id 要求。

**反面证据与应对。** 诊断信息本身可能含路径或 Work 名；应对：导出前预览 + 脱敏 + 用户确认。元数据不足以定位问题；应对：trace_id 可关联服务端审计，不把正文搬到客户端。

**被否决的备选。** ① 默认上传遥测：隐私不可接受；② 调试页展示完整 prompt/context：违反 R52；③ 只写日志无 UI：用户无法自助定位。

### D15 与 TUI 的双端一致与降级

**决策。** 对象与操作的权威是 `ui-contract.md` §1/§2，§9.1 的跨面差异表只登记桌面端差异与降级路径，不是第二套契约。两端共享 view model、协议命令与文案键；桌面增强（富 diff、图片预览、迷你窗、托盘）标为 desktop-only，且 TUI 必须有文本等价路径；反之 alt-screen 紧凑工作台与 OSC 为 TUI-only，桌面不模仿。任一对象在桌面缺失时显示“未接入 + 阶段 + 文档链接”，不造空按钮（M28）。任何新桌面状态若无法由协议表达，禁止实现；先改协议与契约，再实现 UI。

**理由。** 双端同时在线时，语义漂移比功能缺失更危险；用户会在两端看到不同的“完成”与“审批”。

**依据。** 模块 30 §1“共享 view model 与协议、不共享渲染”；`audit-work.md` §6 的“替换渲染层、复用读模型”；R8/R99。

**反面证据与应对。** 桌面富交互会诱使团队加“只在本端”的语义；应对：契约测试 + §9 差异评审 + 新对象必须双端登记。TUI 迭代慢会拖住桌面；应对：允许桌面先行但必须标 gap 与降级路径，不得静默。

**被否决的备选。** ① 桌面自建状态模型：双端必然分叉；② 隐藏未接入对象：违反 M28；③ 为 parity 牺牲桌面体验：允许分层，但语义必须一致。

## 6 线框

以下为 1440×900（或标注尺寸）的桌面线框，只表达信息层级与操作位置，不表达视觉样式。中文按双宽估算；实际实现需按字体度量重排。每图后的“读法”给出不可省略的语义。

### 6.1 主工作台（Work 模式，Lens 收起）

```text
┌─ Kiana ──────────────┬───────────────────────────────────────────────┬─────────────┐
│ Portfolio            │ 支付重构 · 当前焦点                    ⌘K     │ Lens   ⌘L   │
│  支付重构        [1] │ Run: Success | Receipt: Completed             │ (收起)      │
│  文档站迁移      [2] │ Conclusion: Delivered | Verdict: Passed       │             │
│  日志清理        [3] │ Gate: Accept | Work: Running                  │             │
│                      │───────────────────────────────────────────────│             │
│ 收件箱 3             │ 你 09:12  先别动生产配置。                    │             │
│ 审批   1             │ PM 09:13  明白，改为只读检查。 [决策 D-4]     │             │
│                      │ Worker-A 09:20 回执 Completed · Delivered     │             │
│                      │ ! 事实 F-17 已过期，决策 D-4 依据已变化       │             │
│                      │───────────────────────────────────────────────│             │
│                      │ [输入消息…]                         发送      │             │
│                      │ 验收 Verdict: Passed Failed Unverified [详情] │             │
└──────────────────────┴───────────────────────────────────────────────┴─────────────┘
```

**读法。** L1–L4 分层并列且各有缺失态：Run 终态（Success）、Receipt 状态+结论（Completed/Delivered）、verdict+gate（Passed/Accept）、Work 生命周期（Running）；`Gate` 只取 `GateOutcome` 五值，不写 STALE；过期事实以独立行出现并指向受影响决策；验收三态常驻底部，不因已 Passed 而折叠成“完成”；Lens 收起但可一键展开。

### 6.2 Simple 模式（同一 Work，渐进披露）

```text
┌─ Kiana ─────────────────────────────────────────────── [收件箱 3] [审批 1] ┐
│ 支付重构                                                    [显示工作台] │
│ Run: Success · Receipt: Completed · Conclusion: Delivered                 │
│ Verdict: Passed · Gate: Accept · Work: Running                            │
│───────────────────────────────────────────────────────────────────────────│
│ 你 09:12  先别动生产配置。                                                │
│ PM 09:13  明白，改为只读检查。                                            │
│ Worker-A 09:20  回执 Completed · Delivered（2 条证据）      [查看回执]    │
│───────────────────────────────────────────────────────────────────────────│
│ [输入消息…]                                                      发送      │
│ 验收：未提交（无 Verdict/Gate）                             [去验收]      │
└───────────────────────────────────────────────────────────────────────────┘
```

**读法。** Simple 仍保留 L1–L4 分层状态（Run / Receipt+Conclusion / Verdict+Gate / Work）、收件箱、审批与验收入口；隐藏的是 Portfolio、树、预算与调试，而不是风险信息。切换 Work 仍走 `⌘K`，不新增会话。

### 6.3 迷你浮窗（640×168，全局热键）

```text
┌─ 发给：支付重构  [切换] ──────────────────────────────── [x] ┐
│ [ 记录：把刚才的失败原因整理成回执…                      ]    │
│                                                              │
│ 目标 Work 由主窗决定 · 无独立连接                            │
│ [转发中…]                                   [发送] [打开主窗] │
└──────────────────────────────────────────────────────────────┘
```

**读法。** 浮窗不显示 Work 状态、不持有连接、不批准任何东西；提交状态只有“转发中/已转交主窗/未发送”，主进程不可用时草稿保留并可重发。目标 Work 只读显示，修改需回主窗。

### 6.4 收件箱 + ReturnView

```text
┌─ 收件箱 ────────────────────────┬─────────────────────────────────────────────┐
│ [未读 3] [全部] [审批] [失败]   │ ReturnView · 四段（无计数/摘要）            │
│ ● 审批  支付重构  部署…  09:41  │ 回执    r-88 Completed、r-90 Failed         │
│ ● 失败  文档站迁移  构建… 09:33 │ 未完成  验收决策未做；A-31 已过期           │
│ ● 回执 日志清理 Completed 09:12 │ 环境    焦点被 TUI client-7f3 接管          │
│ ○ 回执 支付重构 Delivered 08:55 │ 未决    F-17 已过期                         │
│ 键盘：J/K 移动  Enter 打开      │ [续跑]  [看全部 3 条]  [忽略]               │
│                                 │─────────────────────────────────────────────│
│                                 │ 审批 A-31  部署到 staging                   │
│                                 │ 绑定：Work 支付重构 / Run r-88              │
│                                 │ 到期 09:51（剩 10m）  [打开审批]            │
└─────────────────────────────────┴─────────────────────────────────────────────┘
```

**读法。** 收件箱按 kind 分段且同 `dedup_key` 合并。ReturnView 只含四段：回执、未完成项、环境差异、未决事实，零 model/token，不重放对话；“续跑”是主操作，“看全部/忽略”只影响本地视图，不改变 `read`/ack。审批条目打开后仍需在审批中心决定。

### 6.5 交接包一分钟视图

```text
┌─ 交接包 · 60 秒判断 ─────────────────────────────────────────────────┐
│ 1 状态/严重度  Submitted · 中 · owner TUI 7f3 · epoch 42              │
│ 2 摘要         计划 6/7 完成，等待验收；生产配置保持只读              │
│ 3 待办         验收决策未做；文档站迁移是独立 Work，不受影响          │
│ 4 风险         F-17 已过期；证据 3 条中 1 条 Stale；预算已用 72%      │
│ 5 下一步       continue / redirect / close（必选其一）                │
│ 展开  done/not_done/unknowns/evidence/assumptions/do_nothing/版本     │
│ [continue]  [redirect]  [close]   理由(可选)[____]  复述：…           │
└───────────────────────────────────────────────────────────────────────┘
```

**读法。** 五段固定顺序按 04 D6：状态/严重度、摘要、待办、风险、下一步；其余字段（done/not_done/unknowns/evidence/assumptions/do_nothing、source_version）在展开区；不内联 transcript；接管必须选 continue/redirect/close 并回显 `receiver_synthesis` 复述；租约 CAS 失败显示当前 owner，不是“抢到一半”。

### 6.6 审批中心

```text
┌─ 审批中心 ───────────────────────┬───────────────────────────────────────────┐
│ 按截止时间升序                   │ A-31 部署到 staging          截止 09:51   │
│ ● A-31 部署 staging    剩 10m    │ 风险：中 · blocking · 发起 Worker-B        │
│ ● A-30 读取密钥        剩 02m    │ 绑定：work/run/scope/target/命令哈希… (16) │
│ ○ A-29 写 workspace    已过期    │ 载荷：[完整显示，可滚动，不截断]           │
│                                  │ 授权：无 StandingGrant · Trust：本地        │
│                                  │ [拒绝]  [允许一次]  [允许始终…]            │
│                                  │ [暂停 Work]（独立动作，不是审批决定）      │
└──────────────────────────────────┴───────────────────────────────────────────┘
```

**读法。** TTL 用服务端绝对时间；已过期行只读；批量只拒绝；允许一次/允许始终需显式并有二次确认；暂停 Work 是独立动作（`run.pause`），不是审批决定；左列排序与 R/M24 一致；右侧不得出现“以后再说”这类无审计动作。

### 6.7 Worker / Sub-PM 树 + 回执抽屉

```text
┌─ Worker 与 Sub-PM ───────────────────────────┬ 回执 r-88 ─────────────────────┐
│ 支付重构（PM）                                │ 回执 r-88 · Worker-B          │
│ ├─ Sub-PM 前端（活跃）      预算 18/30        │ Receipt Completed（证据 3）   │
│ │   ├─ Worker-B 构建        完成   r-88       │ Conclusion Delivered          │
│ │   └─ Worker-C 迁移        失败   r-89       │ Verdict Passed · Gate Accept  │
│ └─ Worker-D 文档            运行中 预算 4/10  │ [Available] 测试日志 a1c9…    │
│ 预算合计 24/50 · 失败 1                       │ [Stale] 截图 7c02…            │
│                                               │ [Missing] 基准报告（原因）    │
│                                               │ 失败原因 / 重试条件 / 关闭    │
└───────────────────────────────────────────────┴───────────────────────────────┘
```

**读法。** 树最多一层 Sub-PM；节点显示预算与状态，失败节点不因父节点“活跃”而变绿；子 Work 不出现在左侧焦点列表（R21）；回执抽屉分层显示 Receipt 状态（Completed）、结论（Delivered）、Verdict/Gate 与证据四态、sha 前缀，点击才预览。

### 6.8 断线 / 宿主崩溃

```text
┌─ Kiana ───────────────────────────────────────────────────────────────┐
│ ! 与宿主断开，当前只读 · 最后同步 seq 18421 · 12s 后重连（第 2 次）    │
│   缓存快照 as_of_seq=18421，可能已过期                                │
│ ... 会话与卡片只读显示 ...                                            │
│ 输入框已禁用：恢复后继续；不会本地排队，也不会自动重放写操作           │
│ [立即重试]  [查看诊断]  [复制 trace_id 7f3a…]                          │
└───────────────────────────────────────────────────────────────────────┘
```

**读法。** 断线不隐藏内容但明确标注过期；不把缓存伪装成实时；重连次数与下次时间可见；宿主第三次重启失败后按钮变为“查看日志 / 手动重启”，不无限重试。

## 7 窗口、路由、组件树与状态管理

### 7.1 窗口与路由

| 窗口 label | 内容 | 路由/参数 | capability | 生命周期 |
|---|---|---|---|---|
| `main` | 主工作台 | `/work`、`/work/:uid`、`/inbox`、`/approvals`、`/settings`，查询参数 `run/n/a/v/as_of` | `main.json`：window、event、dialog、opener（仅确认后外部打开）、store | 单实例；关闭按偏好隐藏或退出 |
| `mini` | 迷你 composer | 无路由，固定单页 | `mini.json`：仅 window 显示/隐藏与转发命令 | 热键唤起；失焦可隐藏；不持久 |
| `settings` | 独立设置（可选） | `/settings/general|notifications|shortcuts|diagnostics` | `settings.json`：最小窗口与 store | 单例；主窗关闭时一并关闭 |
| `tray` | 原生托盘菜单 | Rust 侧构建 | 不适用 | 随主进程；不含批准 |

深链统一映射到 `main`：`kiana://w/{uid}/r/{run_id}?n=&a=&v=&as_of=` → `/work/{uid}?run=…`。深链只做**打开与预选**：进入后显示“从链接打开，未切换焦点 [设为焦点]”，不自动改 `focus`（M11/M27），不执行命令、不携带令牌。同一 uid 已在主窗打开时只更新预选并置前，不新开窗。单实例转发由 Rust 完成；第二个进程直接退出并把 argv 交给首实例。

深链解析返回 `LinkResolution` 五态：`Valid` 才预选并显示“从链接打开，未切换焦点 [设为焦点]”；`Superseded{current}` 显示当前版本并标“已被取代”，旧审批不提供批准按钮；`Expired` 显示“已过期”，不提供批准；`Forbidden` 不泄露标题、内容或是否存在；`NotFound` 按墓碑处理。外部 HTTPS 链接只读 ≤10min、需登录；审批动作只在应用内完成（27 D7）。

### 7.2 组件树

```text
AppRoot
├─ ErrorBoundary / I18nProvider / ThemeProvider / ConnectionProvider
├─ MainWindow
│  ├─ TitleBar (ConnectionBadge, InboxBadge, ApprovalBadge, BudgetBadge)
│  ├─ NavRail (Portfolio, Inbox, Approvals, Settings)
│  ├─ RouteOutlet
│  │  ├─ WorkbenchRoute
│  │  │  ├─ FocusConflictBanner
│  │  │  ├─ WorkHeader (Run/Receipt/Conclusion/Verdict/Gate/Work 分层状态, ProfilePin, FactAlert)
│  │  │  ├─ ConversationPane
│  │  │  │  ├─ VirtualMessageList (Message, DecisionCard, ReceiptCard, EventDivider)
│  │  │  │  ├─ Composer (target chip, held/syncing/failed)
│  │  │  │  └─ AcceptanceBar (Verdict + GateOutcome)
│  │  │  ├─ PlanContractPanel (PlanGraph, PlanDiff, ContractDriftBanner, ClarifySheet)
│  │  │  ├─ LensDock (Overview, PlanContract, Workers, Receipts, FactsContext, Budget, Governance, Debug)
│  │  │  │  └─ GovernanceLens (Profile, Workspace, Integrations, Memory, Recovery, Audit, Model, Connectors, Scheduler, Portfolio)
│  │  │  └─ EvidenceDrawer (text/diff/image/PDF sandbox)
│  │  ├─ PortfolioRoute (WorkList, filters, new Work)
│  │  ├─ InboxRoute (InboxList, InboxDetail, ReturnViewPanel)
│  │  ├─ ApprovalsRoute (ApprovalQueue, ApprovalDetail, BatchRejectBar)
│  │  └─ SettingsRoute (General, Notifications, Shortcuts, Diagnostics)
├─ MiniWindow (MiniComposer, ForwardStatus)
└─ SettingsWindow (独立窗口时复用 SettingsRoute)
```

**约束。** 组件不直接调用 IPC，统一经 `protocolClient`；卡片组件只接收 view model，不自行请求或聚合；同一对象只允许一个展示组件（密度用 prop 控制），确保收件箱、时间线、Lens 语义一致。

### 7.3 状态管理

前端只维护一个规范化 store，按域分 slice，禁止在组件内复制权威状态：

| slice | 内容 | 写入来源 | 是否持久化 |
|---|---|---|---|
| `connection` | 状态机、last_seq、重连次数、trace_id | `host://status`、delta 校验、命令响应的 watermark | 否 |
| `entities` | Work/决策/回执/证据/事实/审批/通知按 id 规范化 | snapshot、delta（幂等）、白名单详情读取回填 | 仅快照缓存（Rust 侧）；详情读取不推进 last_seq |
| `focus` | focused uid、epoch、owner、conflict | snapshot、delta（`focus_changed{focus_epoch, owner_client_id, cause}`）；`E_CONFLICT{current}` 只来自命令响应 | 否 |
| `inbox` | 条目、unread、ReturnView | snapshot、delta、`return_view.get` 详情读取、本地忽略 | 本地忽略仅存 prefs |
| `approvals` | 队列、详情、TTL 截止 | snapshot、delta、`inbox.list` + `detail.read{kind:"approval"}` 详情读取；倒计时用服务端绝对时间校正 | 否 |
| `attention` | `AttentionRequest`、claim_epoch、投递级别、deadline | snapshot、delta、`attention.claim`/`attention.response` | 否 |
| `pending` | `idempotency_key` → held/unknown/failed | 本地提交 + 回执 | 否（草稿除外） |
| `prefs` | locale、主题、通知、热键、窗口位置、view_pin | 用户操作 | 是（Rust store） |
| `diagnostics` | 版本、性能标记、最近错误 | 本地采集 | 否 |

应用事件是纯函数 `apply(state, event)`：按 `seq` 幂等，重复丢弃；未知 `kind` 忽略但前进 watermark；`invalidates[]` 触发对应 selector 重算。派生数据（四层状态、排序、计数）全部用 selector 计算，不落 store。详情读取只回填对应实体，不推进 `last_seq`、不改变 watermark。`pending` 的 held/syncing 只影响展示，**不得**改动 `entities` 中的权威值；服务端回执到达后才提交。`view_pin` 按窗口存于 `prefs`，不进入协议。

### 7.4 Tauri 命令与事件白名单

| 名称 | 方向 | 用途 | 校验与限制 |
|---|---|---|---|
| `host_status` | renderer → Rust | 连接/版本/重启次数 | 只读；所有窗口可调 |
| `host_restart` | renderer → Rust | 手动重启宿主 | 仅主窗；限频 1 次/10s |
| `submit_prompt` | renderer → Rust | 发送用户消息 | 仅主窗/迷你窗；`idempotency_key` 必填；`expected_focus_epoch` 必填（服务端 CAS，失配返回 `E_CONFLICT{current}`）；目标 Work 必须存在 |
| `work_command` | renderer → Rust | `work.command`：plan approve/reject（带 `expected_graph_rev`+`graph_hash`）、contract approve/clarify、acceptance submit/prove/replan/close_or_reconcile/accept_unverified、`run.pause` | 主窗；仅白名单 command；CAS 字段透传，冲突返回当前版本 |
| `approval_decide` | renderer → Rust | `AllowOnce`/`AllowAlways`/`Reject` | 主窗；`decision_seq` 必填；暂停 Work 另走 `run.pause`；不接受通知/托盘来源 |
| `inbox_read` / `inbox_ack` | renderer → Rust | 读与 ack 分离 | 主窗；按 id 幂等；ack 不改变 read |
| `notify_ack` | renderer → Rust | `Seen`/`Dismissed`/`Acted` | 主窗；只影响通知投影，不代替审批/验收 |
| `attention_claim` / `attention_response` | renderer → Rust | 认领/回答注意力项 | 主窗；claim TTL 60s、心跳 20s；冲突回答拒绝 |
| `focus_use` | renderer → Rust | 申请焦点 | 主窗；带 `expected_focus_epoch`；不带 `client_id`（`owner_client_id` 由服务端分配）；失败返回当前 owner |
| `detail_read` | renderer → Rust | 详情读取 | 主窗；对象 `kind` 白名单（`return_view`、`handoff`、`approval`、`evidence`、`plan_diff`、`fact`、`budget`、`compile_report`、`audit`、`receipt`）；只读；不推进 `last_seq` |
| `evidence_open` | renderer → Rust | 取预览句柄/内容 | 主窗；jail 校验；不返回任意文件路径 |
| `diagnostics_export` | renderer → Rust | 导出诊断 | 主窗；用户确认；字段白名单 |
| `window_mini_toggle` / `window_main_show` | renderer → Rust | 窗口控制 | 对应窗口 capability |
| `locale_set` / `hotkey_set` | renderer → Rust | 偏好 | 主窗；热键冲突返回结构化错误 |
| `host://snapshot` / `host://delta` | Rust → renderer | 协议数据 | 仅主窗与需要的窗口；schema 校验后转发 |
| `host://status` / `host://error` | Rust → renderer | 连接与结构化错误 | 同上；错误带 trace_id |
| `app://deep-link` | Rust → renderer | 深链预选 | 仅 main；只传校验后的 uid/run 参数 |
| `app://locale` | Rust → renderer | 跨窗口 locale 变更 | 广播；词典版本一致 |

规则：命令名与参数用类型化 schema（由 Rust 类型生成 TS），渲染层无通用 `invoke("exec", …)`；所有写命令在 Rust 侧再次校验窗口 label、参数范围与幂等键，不信任前端。

### 7.5 sidecar 生命周期

状态机：`Starting → Ready → Degraded → Restarting → Failed`（`Stopped` 为正常退出）。启动：Rust 生成每次启动随机的 32 字节令牌，创建进程组（Unix `setsid`，Windows Job Object + `CREATE_NO_WINDOW`），以 stdio JSONL 通信；首行按 §8.3 的 `hello`（`protocol`/`protocol_schema`/`client{purpose,locale}`/`features`/`token`）校验协议与令牌，令牌不进日志、不进 renderer。就绪探测：健康请求每 100ms，启动上限 45s，单请求超时 2s，失败输出截断 16KiB（数值取自 PR3，作为初始值，实测可调）。崩溃：检测进程退出 → 标记 `Degraded` → 按 250/500/1000ms 退避重启，最多 3 次 → 仍失败转 `Failed`，显示日志入口与手动重启。正常退出：发送 `shutdown`，5s 未退则终止整个进程组。stderr 脱敏后轮转保留 8MiB×3。所有窗口共享**同一个** host 连接；不允许 renderer 自建连接。宿主重启后由宿主从自身日志恢复，客户端只重取 snapshot，不重放本地写。

宿主二进制不新写 JSONL 循环：直接复用 `kiana-rpc-print::rpc_mode::RpcServer`（`crates/kiana-rpc-print/src/rpc_mode.rs:623`），在 `new_current_thread` 运行时上 `block_on` 一个 `LocalSet` 执行（入口 `:1068`/`:1078` 要求 LocalSet；`AgentSessionRuntime` 为 `!Send`、扩展派发走 `spawn_local`，见 `:64-66`）；桌面与 TUI 共用同一协议面。关闭用 `CancellationToken` 沿调用链显式传递（不靠超时轮询）：Rust 侧 cancel，宿主在安全点退出，5s 宽限后整组终止。同一会话文件的写者由 `kiana-session-core` 的 `SessionWriterLease` 跨进程独占（`session_writer_lease.rs`：第二个进程得到 `Busy`，不写一个字节），桌面显示“该会话已被另一进程打开”，不回退为第二套写路径。

### 7.6 写路径与读路径

写：`invoke(command)` → Rust 校验 → 补 `idempotency_key` → `kiana-json` 序列化 → JSONL 发送 → 宿主返回 `accepted` → 前端 `pending=held` → 后续 delta 带 `committed/failed` → 更新 UI。2s 无响应显示 `unknown`，可用同一 key 重试或等待对账；**不自动重发**。读：实时流只有 snapshot/delta；delta 必须 `from_seq == last_seq`，否则重取 snapshot。详情读取（`return_view.get`、`inbox.list` + `detail.read{kind:"approval"}`、`detail.read{kind:"evidence"}`、plan_diff、audit、compile_report）是显式一次性请求，只回填对应实体，**不推进 `last_seq`/watermark**，也不触发“已同步到”文案。任何渲染层本地推测都不写回。

## 8 数据结构与接口草图

原则：① 桌面 view model 是**只读投影**，字段全部来自协议或本地偏好，不新增权威状态；② 所有跨进程/落盘 JSON 走 `kiana-json`，Rust 侧不直接用 `serde_json` 输出（R99）；③ 类型由协议 schema 生成到 TS，避免双端手写漂移；生成器选型在 S2 评估，新增构建依赖需同步 `ARCHITECTURE.md` 附录 A；④ view model 不含令牌、绝对文件路径、未脱敏 secrets。

### 8.1 Rust 侧 view model（示意）

**wire 类型不在本模块定义。** 快照、增量与前台视图的唯一来源是 `kiana-session-core` 的 Rust 类型（WP21 §6.5/§6.5.1）；字段名一律 snake_case，TS 由同一 Rust 类型经 manifest/JSON Schema 生成（ts-rs 或等价生成器，选型在 S2 定），本模块不手写第二套。`work_views[]` 的元素固定为 **`WorkForegroundView`（11 字段）**；`WorkTimelineView` 只用于模块 03 的折叠时间线，**不得**作为 `work_views[]` 元素或列表项。

```text
ForegroundSnapshot { schema_version, session_id, watermark_seq,
                     focus: FocusResolution, candidates[], inbox_counts,
                     work_views: Vec<WorkForegroundView>, incomplete }
ForegroundDelta    { from_seq, to_seq, events[] }
WorkForegroundView { work_uid, header_revision, lifecycle, run_terminal,
                     last_receipt_status, acceptance, budget_summary,
                     attention_summary, timeline_cursor, as_of_seq, incomplete } // 固定 11 字段
```

- `focus` **必填**，是 `FocusResolution` 对象，不是 `null`、不是缺省、也不是字符串；`None` 的唯一合法形状是 `{"resolution":"none"}`，`Required` 时 `candidates` 非空。
- `inbox_counts` 的键固定为 `receipt/failure/needs_user/approval/unread`。
- 快照有**顶层 `incomplete`**；`timeline_cursor` 只引用模块 03 的折叠时间线，**不内联时间线**。
- 增量是 `foreground.delta{from_seq, to_seq, events[]}`，事件固定 5 类（`focus_changed`/`entry_appended`/`inbox_added`/`inbox_read`/`receipt_status_changed`）。

以下是桌面 UI 内部投影（renderer 用，字段 snake_case，不进入协议 fixture/golden，也不新增权威状态）：

```rust
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineItem {
    Message(MessageView),
    Decision(DecisionCard),            // id, state(契约 DecisionState 7 值), confidence, fact_refs, evidence_refs
    Receipt(ReceiptCard),              // receipt_id, receipt_status, conclusion_kind, verdict?, gate_outcome?, evidence
    Notice(SystemNoticeView),          // 事实过期、焦点冲突、恢复提示
}

#[derive(Serialize)]
pub struct EvidenceChip {
    pub evidence_id: String,           // sha256，不含路径
    pub handle: EvidenceHandleState,   // Available/Moved/Stale/Missing
    pub sha256: String,
    pub kind: String,                  // text/diff/image/pdf
    pub as_of_revision: u64,
}

#[derive(Serialize)]
pub struct PendingWrite {
    pub idempotency_key: String,
    pub command: String,
    pub state: PendingState,           // Held/Unknown/Failed/Committed
    pub submitted_at: String,          // 服务端时间优先
    pub trace_id: Option<String>,
}
```

**UI 聚合 `workbenchView` 不是 wire。** 桌面端的 `workbenchView`（§8.2）只保存快照引用、本地选择与布局，不序列化到协议、不进 fixture/golden。`WorkHeaderV2`、`AcceptanceSnapshot`、`BudgetSnapshot` 直接复用 WP21/契约定义，不在此重复字段名，避免出现第二套 schema；`AcceptanceView`、`BudgetView` 是模块 30 §8.1 的本地 UI 投影类型（由 snapshot 组合而来），不属于 wire。`RunTerminal`、`ReceiptStatus`、`ConclusionKind`、`Verdict`、`GateOutcome`、`DecisionState`、`FocusResolution` 全部复用 `ui-contract.md` §1 的枚举；`WorkHeaderV2` 只承载身份与 lifecycle，**不是四层聚合**。四层状态由前端按 `WorkForegroundView.run_terminal` + `last_receipt_status` + `acceptance` + `header` 组合渲染，缺任一层显示“未产生”，不推定为通过；不新增协议类型，也不新增“完成”枚举。`FocusView` 的 `conflict` 不属于 view model，只作为命令响应错误出现（§8.3）。

### 8.2 TypeScript 侧类型（由 schema 生成 + 少量本地 UI 类型）

```ts
// 快照、增量与前台视图由 WP21 §6.5 的 Rust wire 类型生成（ts-rs 或 JSON Schema），
// 唯一来源是 kiana-session-core 的 ForegroundSnapshot/ForegroundDelta/WorkForegroundView；
// 禁止在 TS 手写这些类型。生成物字段一律 snake_case。
import type {
  ForegroundSnapshot, ForegroundDelta, WorkForegroundView, ForegroundEvent,
  LinkResolution, HostStatus, UiError,
} from "./generated/schema";

export type Seq = number; // u64；只接受 ≤ Number.MAX_SAFE_INTEGER，超出按 unsupported_state 处理

/** work_views 的元素唯一类型是生成的 WorkForegroundView（11 字段），不是 WorkTimelineView */
export type WorkViews = WorkForegroundView[];

/** 宿主推送帧：snapshot/delta 都直接引用生成类型，不在 TS 重抄字段 */
export type HostFrame =
  | { kind: "snapshot"; snapshot: ForegroundSnapshot }
  | { kind: "delta"; delta: ForegroundDelta };

/**
 * 本地 UI 聚合（WP21 §6.5.1 的 workbenchView）：只放快照引用、本地选择与布局。
 * wire 字段一律取 snapshot 的生成类型，不在此手写；work_views 元素是 WorkForegroundView。
 */
export interface workbenchView {
  snapshot: ForegroundSnapshot; // 含 schema_version/session_id/watermark_seq/focus/candidates/inbox_counts/work_views/incomplete
  deltaCursor: Seq;             // UI 侧基线，等于 snapshot.watermark_seq
  selectedWorkUid: string | null; // 本地选择，不写协议
}

/** 5 类 ForegroundEvent 由协议生成，TS 只做 discriminated union 映射，不另造事件名 */
export type DesktopEvent =
  | { kind: "foreground"; event: ForegroundEvent }
  | { kind: "host_status"; status: HostStatus }
  | { kind: "host_error"; error: UiError }
  | { kind: "deep_link"; linkResolution: LinkResolution }; // 只传解析结果，不传可伪造的裸 uid

/** 本地待提交写显示态（UI 类型，不是 wire）；权威值仍在服务端 */
export interface PendingWrite {
  idempotency_key: string;
  command: string;
  state: "held" | "unknown" | "failed" | "committed";
  submitted_at: string;
  trace_id?: string;
}

// UiError 由 WP21 §6.12 的 Rust wire 类型生成：8 个 snake_case 字段
// （state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action），
// actions[]/severity 只是 message_key 驱动的客户端渲染映射，不是协议字段。
export type { UiError } from "./generated/schema";
```

**约束。** wire 字段一律 snake_case（`schema_version`/`session_id`/`watermark_seq`/`inbox_counts`/`work_views`/`from_seq`/`to_seq`/`focus_epoch`），`schemaVersion`/`watermarkSeq`/`fromSeq`/`toSeq`/`lastSeq` 等 camelCase 禁止进入协议、fixture 或 golden；UI 内部需要使用 camelCase 时只在 renderer 边界转换。`message_args` 只放可本地化的原始值，不放已拼接句子；`UiError` 的 `reason` 是稳定代码，不是英文文案；`actions[]`/`severity` 只是按 `message_key` 渲染的客户端派生，不是 wire 字段；可选字段缺失不推断成功。

### 8.3 协议命令与事件（与 WP21 对齐）

所有命令请求、响应与事件都套 `ui-contract.md` §4 的统一信封（`schema_version`、`kind`、`type`、`work_uid`、`contract_hash`、`revision`、`owner_epoch`、`seq`、`watermark`、`origin`、`ids[]`、`invalidates[]`、`evidence_refs[]`、`payload`、`trace_id`，事件帧共 15 字段且不含传输代际 `v`），下表只列业务字段；JSON 走 `kiana-json`。命令面是**封闭白名单**，白名单外一律拒绝；按钮必须映射到唯一命令，未实现命令标只读/未启用，不显示按钮（M18）。

| 命令 | 关键请求字段 | 成功回执 | 幂等/CAS |
|---|---|---|---|
| `work.command` | `command, work_uid?, expected_revision?, expected_graph_rev+graph_hash?, acceptance_key?, idempotency_key, payload` | `accepted` + 后续 delta | 同 key 重试安全；CAS 不符返回 `E_CONFLICT{current}`；白名单见 §7.4 |
| `approval.decide` | `approval_id, decision_seq, decision: allow_once|allow_always|deny, scope?: session|local|project, reason?` | `accepted` / `E_CONFLICT{current}` | `decision_seq` CAS；已过期/已决定按 `E_CONFLICT` 返回当前状态；暂停 Work 走 `run.pause`，不进 decision |
| `inbox.read` / `inbox.ack` | read：`ids[]`；ack：`ids[]` + `dedup_key` | `accepted{unread_count}` | 幂等；读≠ack，ack 不改变 read；通知的 Seen/Dismissed/Acted 不写进 InboxItem（M29） |
| `focus.use` | `work_uid, expected_focus_epoch` | `applied{focus_epoch}` / `E_CONFLICT{reason:"focus_epoch_mismatch", current}` | 租约 CAS；不带 `client_id`（owner 由连接分配）；失败不重试抢锁 |
| `attention.claim` / `attention.response` | `request_id, claim_epoch`；response 另带答案 | `applied` / `E_CONFLICT` | 04 已启用；claim TTL 60s、心跳 20s；旧 epoch 返回 `E_STALE_CLAIM`，冲突回答拒绝 |
| `notify.ack` | `id, fact: seen|dismissed|acted` | `accepted` | first-wins，重复 ack 不报错；三值与 InboxItem/ReadReceipt 不互相推导（M29） |
| `detail.read` | `kind` 白名单 + id（`return_view`、`handoff`、`approval`、`evidence`、`plan_diff`、`fact`、`budget`、`compile_report`、`audit`、`receipt`） | 只读视图 + `as_of_seq` + `source_version` | 幂等只读；不推进 `last_seq`/watermark |

验收动作按契约 §2 经 `work.command` 透传：`acceptance.submit|prove|replan|close_or_reconcile|accept_unverified`，`AcceptanceKey` 原样携带；`accept_unverified` 仅用户可发且必须二次确认。客户端不拼装 `AcceptanceDecision`，不自行组合“测试通过 + 接受”，也不存在裸 `finish` 旁路。成功响应为 `result` 帧 `{v,id,result}`；失败为 `error` 帧 `{v,id,error}`（含稳定 `code`，`data` 可带 `trace_id`），错误码可本地化映射。

**首帧 `hello`（对齐 WP21 §6.3）。** 每个连接的第一帧，`hello` 成功前不得发其它命令；请求只有 5 个键：

```json
{"method":"hello","params":{
  "protocol":{"min":1,"max":1},
  "protocol_schema":{"min":3,"max":3},
  "client":{"purpose":"desktop","locale":"zh-CN"},
  "features":["foreground.v3","detail.read","approval.cas"],
  "token":null
}}
```

- 请求不含 `v`、`capabilities`、`lastSeq`/`last_seq`；`capabilities[]`、`last_seq`/`ack_watermark` 只在响应里由服务端给出。
- 缺 `protocol_schema` 或 `max < 3`：进入 legacy 投影（`schema_version:1`、`legacy_projection:true`）；`min > 3`：`E_PROTOCOL_VERSION` 并关闭连接；第二次 `hello`：`E_ALREADY_INITIALIZED`。
- 错误码一律 `E_*` 常量，禁止小写裸名（`unsupported_version` 等写法作废）。
- `token` 只在本帧由 Rust 主进程注入，不进 renderer；`limits` 的键同样 snake_case（`max_line_bytes`/`event_retention` 等）。

### 8.4 一次写的时序

```text
renderer                 Rust 主进程                     kiana-host
   |  invoke submit_prompt   |                                |
   |------------------------>| 校验窗口/参数/idempotency_key   |
   |                         |--- JSONL work.command -------->|
   |                         |                                | 校验 CAS
   |                         |<-- accepted {code:"ok"} -------|
   |<-- held (pending) ------|                                |
   |                         |<-- delta from=18421 to=18423 --|
   |<-- committed -----------|<-- (含 committed 事件) ---------|
```

失败分支：CAS 冲突 → `E_CONFLICT{current}`，界面显示他端当前值；2s 无响应 → `unknown`，保留同 key 供重试；连接断开 → `failed` 并保留草稿。客户端从不本地推进 `seq`。

### 8.5 JSON、版本与兼容

- 所有协议与缓存 JSON 使用 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；Rust 结构体序列化后必须经其输出，禁止 `serde_json::to_string` 直出（R99）。
- envelope 至少含：`schema_version`、`kind`、`type`、`work_uid`、`contract_hash`、`revision`、`owner_epoch`、`seq`、`watermark`、`origin`、`ids[]`、`invalidates[]`、`evidence_refs[]`、`payload`、`trace_id`（事件帧 15 字段，不含 `v`）。
- wire 字段名一律 snake_case；`schemaVersion`/`watermarkSeq`/`fromSeq`/`toSeq`/`lastSeq`/`maxLineBytes`/`eventRetention` 等 camelCase 禁止进入协议、fixture 或 golden。TS 类型由 `kiana-session-core` 的 Rust wire 类型生成，不在前端手写。
- 兼容规则：未知 `kind` 忽略并前进 watermark；未知字段丢弃但可观测；未知枚举值不得映射为成功/通过，显示 `unsupported_state` + 原始代码；`contract_hash` 不匹配时进入只读并提示升级，不允许写。
- `seq` 在 session 内单调；`watermark` 只由服务端推进；客户端缓存 key 必须含 session + seq。
- 快照缓存带 `schema_version` 与 `as_of_seq`；版本不兼容直接丢弃，不做迁移渲染。

### 8.6 证据预览与深链解析

```rust
pub enum PreviewRequest {
    Text { max_bytes: u32 },
    Diff { max_bytes: u32 },
    Image { max_dimension: u32 },
    Pdf { max_pages: u16 },
}
pub enum PreviewResponse {
    Text { content: String, truncated: bool },
    Diff { hunks: Vec<DiffHunk>, truncated: bool },
    Image { bytes_ref: String, width: u32, height: u32 }, // bytes_ref 由 Rust 提供，非路径
    Pdf { pages: u16, bytes_ref: String },
    TooLarge { limit: u64, actual: u64 },
    Unsupported { reason: String },
}
```

预览只在 sandbox 中渲染，禁脚本、禁外部网络；`bytes_ref` 为 Rust 管理的临时句柄，renderer 拿不到任意路径。深链解析为强类型：

```rust
pub struct DeepLink {
    pub work_uid: String,          // 长度/字符集校验
    pub run_id: Option<String>,
    pub preselect: Option<Preselect>, // node/approval/evidence/as_of
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LinkResolution {
    Valid,                                // 唯一可预选的状态
    Superseded { current_revision: u64 }, // 显示当前版本；旧审批不可批
    Expired { reason: String },           // 显示已过期，不提供批准
    Forbidden,                            // 不泄露标题/内容/是否存在
    NotFound,                             // 墓碑
}
```

打开时先解析当前权威并返回 `LinkResolution`：只有 `Valid` 预选；`Superseded` 打开当前版本并说明旧版本已失效；`Expired` 只读；`Forbidden`/`NotFound` 显示结构化错误并记录 trace_id，不打开任意 URL，也不区分“无权限”与“不存在”以外的细节；任何状态都不自动切换焦点（M11/M27；27 D7）。

## 9 与 TUI 的双端对照与跨端交接

### 9.1 跨面差异表（X01–X19）

**权威声明。** 对等结论与 P-ID 以模块 30 §9.1 为唯一来源，本表只登记桌面端差异与理由，不另写对等结论，也不构成第二套契约。行 ID 使用本模块的 X01–X19；「30 P-ID」列给出与模块 30 §9.1 的映射，一行对应多个 30 项时并列。对象、操作与结论仍以 `ui-contract.md` §1/§2 为准，冲突时以契约与共享 fixture 为准。状态含义沿用模块 30 的五个代码：`same` = 形态不同但字段、操作、语义一致；`desktop-enhanced` = 桌面多一种表现，TUI 有文本等价路径；`gap` = 一端缺失，必须登记并在阶段中关闭；`tui-only` = 终端独有，桌面不模仿；`desktop-only` = 桌面独有入口，不新增语义。

| ID | 30 P-ID | 对象 | TUI（模块 30） | Desktop（本文） | 状态 | 差异/理由 |
|---|---|---|---|---|---|
| X01 | 30-P01 | 四层完成状态 | 状态带一行 + F2 工作台详情 | Header 四段 + 详情卡 | same | 文案键共用；四层均由前端口径组合，不新增协议类型 |
| X02 | 30-P02 | PM 决策 | 时间线内联卡 + Enter 展开 | 卡片 + Lens 详情 | same | 桌面可加宽理由区；枚举同契约 DecisionState 7 值 |
| X03 | 30-P01 | 回执 | 一行 + 文本详情 | 卡片 + 抽屉 | same | 桌面支持结构化 diff；ReceiptStatus/ConclusionKind 分层一致 |
| X04 | 30-P06 | 证据句柄 | 分级文本读取、32KiB 分页 | 文本/diff/图片/PDF 沙箱预览 | desktop-enhanced | TUI 文本路径为等价基线；富预览为 desktop-only |
| X05 | 30-P07 | 事实与 needs_review | 徽标 + 详情 | 徽标 + 事实页 | same | — |
| X06 | 30-P08 | 验收三态 | 底部三键 + 确认 | 底部验收条 + sheet | same | 两者都必须 CAS；用户侧动作集相同（提交/重验/接受未验证/关闭或对账） |
| X07 | 30-P03 | 收件箱 | F4 收件箱 | `/inbox` + 标题栏徽标 | same | 同 `dedup_key`；读与 ack 分离 |
| X08 | 30-P03 | ReturnView | 切回顶部条 | banner + 恢复动作 | same | 动作同为续跑/查看全部/忽略；改道与关闭在 takeover 中 |
| X09 | 30-P13 | 交接包 | 文本卡：04 D6 五段 + `/work handoff` | 结构化卡：同一五段 + 展开证据与适用版本 | same | 唯一定义是 04 D6；两端口径逐字一致，无缺口 |
| X10 | 30-P04/30-P05 | 审批卡 | F5 覆盖层、80 列字段 | Approval Center 双栏 | same | 五动作一致；批量仅 Reject；桌面批量作用于当前页 |
| X11 | 30-P12 | 记忆候选 | 列表 + review 命令 | 事实页/收件箱行 | same | 同 R84–R85 |
| X12 | 30-P09 | 预算账本 | 状态栏 + 文本面板 | Header 徽标 + Lens（祖先链路、告警带、四种动作） | desktop-enhanced | TUI 文本面板为等价基线 |
| X13 | 30-P10 | CompileReport | 文本调试面板 | 调试页 | same | 桌面可导出元数据 |
| X14 | 30-P11 | Sub-PM 树 | 缩进树 | 树 + 节点详情 | same | 都限一层 Sub-PM |
| X15 | 30-P14 | 通知 | 状态行、OSC、响铃 | 系统通知、toast、托盘 | desktop-enhanced | R94 两侧一致：只能 Open；AckFact 三值同源 |
| X16 | 30-P17 | 迷你浮窗/托盘/热键 | 无 | 有 | desktop-only | G2；不新增语义 |
| X17 | 30-P17 | 富媒体预览 | 无（文本等价） | 图片/PDF/diff | desktop-only | G3；必须有文本回退 |
| X18 | 30-P18 | alt-screen 紧凑工作台 | 有 | 无 | tui-only | 桌面不模仿 |
| X19 | 30-P15 | 焦点租约与接管 | 焦点横幅 + 切换命令 | 焦点条 + `⌘K` + 接管确认 | same | 同一 03 D8 的 `focus_epoch/owner_client_id`；租约参数读 `hello.limits` |

映射说明：30-P01 拆为 X01/X03；30-P02 的会话/时间线由 §5 D2 承载，X02 是其内联决策卡；30-P03 拆为 X07/X08；30-P17 拆为 X16/X17；30-P04/30-P05 合为 X10。30-P16（计划/合同结构化审阅）由 §5 D3.2 承载，不在本表另立结论。本文旧版的 P 前缀行号与 X 编号按序号一一对应，外部引用请改用 X 编号并按「30 P-ID」列回查。

### 9.2 跨端交接流程

1. **Desktop → TUI 继续。** 桌面提交后收到 `committed` 再离开；TUI `focus.use` 带 `expected_focus_epoch` 接管，owner 由连接分配。桌面经 delta 的 `focus_changed` 被动转只读，显示“TUI 已接管”；只有写命令返回 `E_CONFLICT{current}` 时才出现冲突提示。用户可“跟随”或再次申请；未提交草稿留在桌面本地，不自动发送。
2. **TUI → Desktop 接手。** 桌面取 `ForegroundSnapshot`，以 `watermark_seq` 为基线；若焦点仍属 TUI，显示当前 owner 与租约到期时间，用户显式申请接管。ReturnView 只给四段列表（回执、未完成义务、环境差异、未决事实），**不给**“离开期间”计数或摘要；需要数量时由 UI 对收到的列表本地 `len()`，不回传、不进 fixture。
3. **双端同时审批。** 先到服务端的 `decision_seq` 获胜；另一端显示 `E_CONFLICT{current}`，`decided_by`/当前状态放在错误明细里，不覆盖、不重复通知；通知按 `dedup_key` 合并。
4. **双端同时验收。** `AcceptanceKey` CAS；失败端显示已生效的三态与 ReasonCode；不允许“再接受一次”或把 Unverified 改成 Passed。
5. **已读、ack 与通知确认。** 三套事实分别存储、不互相推导（M29）：`InboxItem.read` 与 `inbox.ack` 分开；通知 `AckFact` 的 Seen/Dismissed/Acted 各自 first-wins；`ReadReceipt` 只表示“看过注意力请求”。Seen 只清通知未读，Dismissed 不减未读（R93）。
6. **深链交接。** 从 TUI/通知/外链打开桌面时先解析 `LinkResolution`：只有 `Valid` 预选，`Superseded`/`Expired`/`Forbidden`/`NotFound` 按 §8.6 处理；用户点“设为焦点”才申请租约，避免远端点开链接抢走正在输入端的焦点。
7. **断线并存。** 桌面断线只读，TUI 继续写；桌面恢复后以 snapshot 为准，绝不本地重放；TUI 的写会出现在 delta 中。
8. **同 Work 双开。** 两端可同时查看，`view_pin` 各自独立；写域由 CAS/租约裁决，不由“哪个窗口在前”决定。

### 9.3 必须登记的桌面差异项

本表 G 编号仅在本模块内标识桌面差异项，不是模块 30 §11.1 的 G1–G11（实现缺口）；跨文档引用时必须注明所属模块（如 `31-G2`、`30-G1`）。

| ID | 差异项 | 影响 | 关闭阶段 |
|---|---|---|---|
| G2 | 迷你窗/托盘/全局热键仅桌面 | 常驻体验不可移植 | 不关闭，标 desktop-only |
| G3 | 富媒体预览仅桌面 | 终端只能读文本证据 | 不关闭；文本等价必须保持 |
| G4 | 自然语言自动切焦点两端都无 | 用户需显式切换 | V1 不关闭 |
| G5 | 桌面无 alt-screen 紧凑工作台 | 低带宽场景不适用 | 不关闭，标 tui-only |
| G6 | 多窗口仅桌面 | 审批/设置可独立开窗 | 不关闭，标 desktop-only |

**规则。** 任何新对象若只在一端实现，先在此表登记，再进入开发；未登记的差异视为缺陷。原 G1（“TUI 无 handoff 一分钟视图”）已撤销：交接包以 04 D6 五段为唯一定义，模块 30 的文本卡与桌面结构化卡同段同义（X09），不再列为缺口；G 编号保持不变，避免其他模块引用失效。

## 10 与其他模块的接口

| 模块 | 桌面消费什么 | 桌面不定义什么 | 契约点 |
|---|---|---|---|
| 01 目标与约束 | 目标、约束、成功标准，显示在 Work 概览 | 不定义目标语义 | WorkHeader/GoalView |
| 02 Work 账本 | 生命周期、revision、四层状态的权威值 | 不写 Work 状态 | `work.command` + revision CAS |
| 03 会话与焦点 | 焦点候选、焦点解析、ReturnView、收件箱语义 | 不本地排序/不自动切焦点 | `focus.use`、`FocusResolution`、`ReturnView` |
| 04 人的注意力 | `AttentionRequest`、DeliveryLevel、SLA、claim | 不决定是否该打扰 | 通知/claim 协议 |
| 05 PM 编排 | 决策、Sub-PM 结构 | 不生成决策；计划与合同不在此定义 | 决策卡（DecisionState 7 值） |
| 06 计划与任务图 | PlanDocument/PlanGraph/PlanView、ClarificationRequest、ContractApproval、ContractDriftEvent | 不生成/不改写计划 | `work.command(plan.approve|plan.reject)`（`expected_graph_rev+graph_hash`）、`contract.approve`；D3.2 |
| 07 Worker 委派 | Worker 状态、交接包、回执链接 | 不调度 Worker | `HandoffPacket`（04 D6）、子 Work 引用 |
| 08 Worker 运行时 | Run 终态、WorkerPhase、WorkerReceipt | 不执行 Worker | RunTerminal/Run 事件 |
| 09 Agent Profile SDK | ProfilePin（id@rev#hash）、ProfileLifecycle、ResolutionReport、ProfileDrift | 不解析、不选型 | `/profile show|why|diff`；allow_deprecated 与 P0–P3 漂移；P2 时旧 Run 显示 Interrupted/Superseded |
| 10 调度 | SchedulerView、Occurrence、AdmissionDecision/RejectReason、PauseRequest | 不调度、不排队 | `run.pause`/`run.resume`；`/scheduler status|explain` |
| 11 预算治理 | 预算快照、阻塞、降级动作 | 不算预算 | `BudgetSnapshot/Blocked`；R44–R49 |
| 12 上下文编译 | CompileReport 元数据 | 不展示正文 | R52 |
| 13 事实版本图 | FactState、needs_review、依赖关系 | 不改事实 | 事实/证据引用 |
| 14 工作区与环境 | WorkspaceRevision、Coverage、IsolationTier、NetworkPolicy、EnvironmentIdentity、WorkspaceLease/WriterToken、MergeOutcome | 不绑定、不合并工作区 | `env status`、`/workspace bind|lease|merge|re-probe`；bind 只能收紧、mismatch 拒绝；merge 只列冲突不自动解决；secret 只显示占位 |
| 15 回执与证据 | 回执、证据句柄四态、预览内容 | 不持久化回执 | R65–R68 |
| 16 验收门 | 三态建议、GateOutcome、24 ReasonCode、AcceptanceKey | 不判定通过 | 验收 CAS |
| 17 记忆/RAG | 候选与正式记忆、Tombstone、ConflictRecord | 不让候选直接影响决策 | R84–R85；list/show/search/why/correct、三种删除 + `TombstoneV2`/`DeletionReport`；Quarantined 不注入 |
| 18 信任边界 | TrustLabel、SecretUse、权限范围 | 不做权限判定 | 审批绑定字段 |
| 19 审批中心 | ApprovalRequest、TTL、decision_seq、StandingGrant | 不实现审批状态机 | `approval.decide` |
| 20 恢复与失败 | OutcomeUnknown、三个 NeedsManualReconciliation、RecoveryProposal 9 动作、DeadLetter、EffectJournalEntry | 不自动重试成成功 | 恢复卡；M9 三个命名空间分栏 |
| 21 审计 | AuditEvent 15 字段、AuditQuery keyset、VerifyReport、ReplayPlan | 不在本地伪造审计 | 诊断页跳转；ReplayPlan 默认不调模型/无外部副作用；按 M14 拆分审计追加、证据保留、墓碑、`Historical` 事实四个历史视图，不合并成单一“历史” |
| 22 评测与门禁 | GateStatus、EvalReport、pass^k、TrialStatus | 不判定门禁 | STALE/BLOCKED/EXPIRED；pass^k None 显示 UNVERIFIED |
| 23 变更集成 | CompositeRecord、IntegrationOutcome、Conflict、tested_sha/accepted_sha | 不做合并与 landing | `/integration status|show|retry|explain|cancel|landing` |
| 24 身份与连续性 | Principal/Tenant/IdentityLink、WorkScopeHeader/ViewerAccess、identity_event_seq | 不做多主体与转移 | v1 单安装主体；转移/可见性/share 标未启用 |
| 25 数据生命周期 | StoreStamp、QuotaWatermark、retention/backup、Tombstone/DeletionReport | 不执行删除/备份 | `/storage`；备份恢复只走 CLI |
| 26 模型能力适配 | ModelFingerprint、FitDecision、CapabilityDrift | 不选模型、不打分 | `/model status`；不显示分数/星级/排名；Unknown fail-closed；A2A 远端结果不自动 Accepted |
| 27 通知投递 | NotificationRecord、去重、ack 事实 | 不自行去重规则 | R93–R95；AckFact 三值 |
| 28 Work 组合 | PortfolioSnapshot/ReadGap、WorkRelation、MergeRequest；pin overlay≠focus | 不做合并 | `/portfolio list`；R96 |
| 29 连接器生命周期 | ConnectorInstallation（6 态/11 类脱敏错误）、BindingSession、WorkGrant/CapabilityGrant、EffectJournalEntry、kill switch、不可逆 effect 一次性绑定 | 不安装、不授权 | `/connector status|install|reauth|disconnect`；revoke/retry/审计导出；凭证值不出 host |
| 30 TUI | 共享 view model、文案键、跨面差异表 | 不共享渲染 | §9 本表 |
| WP21 协议 | snapshot/delta/envelope/命令 | 不自造事件 | `ui-contract.md` §4 |

**接口原则。** 桌面只消费已发布的读模型；若某字段不存在，登记为后端缺口（§11），不从前端拼凑。任何跨端语义变化先改 `ui-contract.md` 与 WP21，再改两端。

## 11 Kiana 现状差距与落地切入点

### 11.1 现状差距（真实路径）

| 差距 | 证据 | 对桌面的影响 |
|---|---|---|
| 无桌面工程 | 仓库无 `desktop/`、无 Tauri 依赖、无 `kiana-host` crate；根 workspace 也刻意排除 tauri | 需要新独立 workspace 与 sidecar 二进制 |
| 事件是会话/Agent 中心，不是前台视图 | `crates/kiana-rpc-print/src/event_feed.rs:234` `WireEvent`；`:374` 经 `kiana_json::js_object::stringify` 发布；`:59-63` `EventChannel::{Volatile,Durable}`；`:44/:46` 队列与 durable 容量均为 4096；`:50` 15s 心跳；`:52` `server.connected`；`:416` `subscribe`；`daemon.rs:439` `channel_for_event_type` | 没有 snapshot/delta/watermark、focus/inbox/approval 视图事件 |
| work 命令面窄 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516` 仅 6 个 `work.*` 字符串命令；`:1937` `get_commands`；`rpc_types.rs:84` `RpcCommandType` 33 个变体；`:659` `RpcSessionState` | 缺 approval.decide/focus.use/inbox.read/acceptance 等；新增须同步 ALL/as_str/RpcCommand/dispatch/get_commands/spec/tests（见 `code-tui-host.md` §8.5） |
| 裸 `finish_work_verification` 旁路 | `crates/kiana-rpc-print/src/rpc_mode.rs:333`、`:1501`；`crates/kiana-session/src/panel_commands.rs:284`；实现见 `crates/kiana-session/src/agent_session/work_api.rs:115-141` | 它可直接写验收结果；桌面必须只经 gate 命令，禁止调用该旁路（M18） |
| 会话事件非视图模型 | `crates/kiana-session/src/agent_session/types.rs:154` 共 28 种 `AgentSessionEvent` | 无四层状态、证据句柄、预算、CompileReport 的前台投影 |
| `/work` 命令明确 `tui:false` | `crates/kiana-session/src/panel_commands.rs:95-102`（`work` 与 `restore` 均 `tui:false`） | 桌面需要独立命令面与入口，不能复用面板命令假定 |
| Work 模型与契约有落差 | `crates/kiana-session/src/subagent/work_store.rs:898` `WorkLifecycle`（含 Accepted 等 10 态）、`:980` `WorkHeader`；`subagent/verify.rs:88` `WorkVerdict`、`:110` `WorkAcceptanceDecision` | 需要把“验收事实”（Verdict/GateOutcome/AcceptanceDecision）与“Work 生命周期”分开映射：`Accepted` 是 L4 生命周期状态、只由 gate 写入，是 Work 级终态，不是 Run 终态或第四种 verdict（R1/R2；02 D5；`ui-contract.md` §1.1） |
| 审批仅会话内 | `crates/kiana-session/src/approval_broker.rs:145` `ApprovalView`；`:25-29` append-only custom entries；`:218` `fold_approvals` | 无跨客户端 `decision_seq`/TTL/九态；需 19 与协议补齐 |
| sidecar 不能自建线程模型 | `kiana-rpc-print::rpc_mode::RpcServer`（`rpc_mode.rs:623`）的入口 `:1068`/`:1078` 要求 `LocalSet`；`AgentSessionRuntime` 为 `!Send`（`:64-66` 注释，扩展派发走 `spawn_local`）；`kiana-session-core/src/session_writer_lease.rs` 提供跨进程 writer lease | 必须复用现有 `new_current_thread` + `LocalSet` 循环，不另起第二个 JSONL 循环；取消用 `CancellationToken` |
| 无协议回放与桌面 E2E | 无 Playwright/tauri-driver 配置、无 JSONL 回放夹具 | §12 的自动化验收需新建 |
| 无共享文案目录与 a11y 基线 | host 侧无 message catalog；前端不存在 | 双端文案与 i18n 必须从 S1 建 |

**结论。** 桌面不能“接一个 Tauri 壳”就完成；工作量主要在宿主协议与视图投影（S1–S3），UI 只是消费端。`render_core` 仍为实验性，不作为桌面依赖。

### 11.2 落地阶段（每阶段独立可验收）

| 阶段 | 范围 | 真实入口验收（AC） | 不包含 |
|---|---|---|---|
| S1 只读骨架 | 新建 `desktop/`（Tauri 2 + React，独立 workspace，**不把 tauri 依赖带入根 workspace**）与 `crates/kiana-host` sidecar（根 workspace 成员，仅依赖 `kiana-rpc-print`/tokio，无 Tauri）；sidecar 复用 `RpcServer` 的 `new_current_thread` + `LocalSet` 循环，`CancellationToken` 关停，`SessionWriterLease` 防双写；令牌握手、进程组、stdio JSONL；采用 WP21 §6.5 的 `ForegroundSnapshot`/`ForegroundDelta`（`work_views: Vec<WorkForegroundView>`，`focus` 必填，时间线只以 `timeline_cursor` 引用、不内联；共享视图类型只在 `kiana-session-core` 定义一次，`kiana-interactive` 与 `kiana-rpc-print` 均依赖它，TS 由同一 schema 生成，30/31 引用同一份；若后续拆出 tauri-free 的 `kiana-work-protocol`，须同步 `ARCHITECTURE.md` 附录 A 并迁移）；主窗只读渲染 | 用真实 daemon/真实 Work 启动桌面可见内容；无 mock；杀宿主出现断线 banner；不提供任何写命令；`cargo check -p kiana-host` 在根 workspace 通过 | 审批、验收、多窗、通知 |
| S2 写通路 | `submit_prompt`、`work.command`（含 plan/contract/acceptance/`run.pause`）、`approval.decide`、`inbox.read`/`inbox.ack`、`notify.ack`、`attention.claim/response`、`focus.use`；幂等键、held/unknown、CAS 冲突、Rust 白名单 | 桌面创建并继续一个真实 Work，TUI 同刻可见；桌面批准后 TUI 显示已决定；提交中断不重复副作用；所有验收路径经 gate 命令，**不调用 `finish_work_verification`** | 富媒体、托盘、迷你窗 |
| S3 对象全覆盖 | D3 的 15 类高频对象 + D3.1 矩阵的 S3 行；验收 CAS、证据文本/diff、事实、预算、记忆候选、CompileReport、Sub-PM 树、交接包五段（04 D6） | 桌面独立走通“目标→决策→派工→回执→三态验收”；**矩阵每行均有入口或未接入登记**，人工核对清单通过；handoff 与 TUI 同为 same | 系统通知、离线优化 |
| S4 注意力与治理只读 | DeliveryLevel 通道映射、≤6 次/小时、DND、托盘徽标、系统通知、ack 事实；治理页只读子页（Profile/工作区/集成/记忆/恢复/审计/模型/连接器/调度/Portfolio） | 20 条脚本化注意力事件下 Active+Immediate ≤6，blocking 不丢；点通知只打开预选；治理页每个字段来自真实读模型，无读模型显示“未接入” | 多端竞态加固；治理写操作 |
| S5 多端加固 | snapshot/delta 空洞重取、租约冲突、审批/验收 CAS、通知去重、深链、离线只读 | 双客户端竞态只有单赢家；注入 seq gap 后自动重取；深链不抢焦点；恢复不重放 | 平台增强 |
| S6 桌面增强 | 迷你窗、全局热键、托盘菜单、图片/PDF 预览、多窗 capability、置顶探测 | 热键冲突可见；主进程不可用时迷你窗显示未发送；Wayland 有降级；负向 IPC 测试通过 | 质量门收尾 |
| S7 质量与发布 | a11y、i18n、性能预算、安全审计、更新签名/回滚/kill switch、诊断导出 | axe 无 critical；屏幕阅读器清单通过；参考机 p95 达标；CSP/白名单负测；签名更新可回滚 | 后续能力 |

**阶段判据。** 每阶段必须在真实入口可演示、可自动复现；不允许用“历史回归总数”替代（L51）。S1/S2 是硬前置，S3 起可按对象/模块并行；S4 的治理页先只读，写操作留在 CLI 或后续阶段并显式登记。S6 的平台 spike 可提前，但不得阻塞 S1–S3。

## 12 验证与评估

### 12.1 可用性指标

以下为**设计目标**，不是已测得结果。方法：12 名目标用户、组内可用性测试 + 任务后访谈；关键任务重复 2 次；记录屏幕与操作日志（经同意）。通用指标的判据、样本量与对照臂（A0/A1/A2/B/C）统一由模块 22 的共享评测表定义，模块 30 与本文只引用同一份口径，不各自复制阈值；本表只补充桌面侧采集方式与分端阈值理由。

| 指标 | 定义与采集 | 目标 | 关联决策 |
|---|---|---|---|
| 60 秒选择正确率 | 被打断后回到 ReturnView，60s 内选择“续跑/查看全部/忽略”且与任务后访谈判定的正确选项一致；屏幕录制 + 操作日志 | ≥85%（与 30/22 共享表同一判据；分端复测不得改判据） | D2/D5/D8 |
| 交接判断正确率 | 阅读交接包 04 D6 五段后，60s 内正确说出“能否接手、缺什么”的比例 | ≥80% | D3 |
| 误批率 | 同一脚本化风险审批集、同一 ground truth；错误 Allow 占可批次数比例；关键风险（不可逆/泄密）单列；双人盲评 | 关键风险 0；总体 ≤2%（与模块 30 发布门统一；30 的 ≤5% 仅作 S2–S4 过渡值） | D9 |
| 打断频率 | 8 小时工作中 Active/Immediate 次数；服务端投递日志 | ≤6 次/小时；相关性评分 ≥4（1–5 量表） | D4 |
| ReturnView 首屏 | 从切回到看到 ReturnView 四段首屏（列表本地 `len()`，无计数/摘要）的 p95 | ≤1s（WebView 分端阈值；TUI 的 ≤300ms 不同端，同端比较） | D8 |
| 恢复时间 | 断线恢复到可写、且无本地重放的 p95 | ≤5s；静默写 0 | D6/D8 |
| 全链路成功率 | 分母为所有完成“目标→验收”的真实任务（含中途打开过 TUI 的），分子为全程未打开 TUI 的任务 | ≥90% | §11.2 S3 |
| 可访问任务成功率 | 屏幕阅读器完成 5 个核心任务 | ≥90% | D11 |
| 主观可用性 | SUS | ≥75 | 全局 |
| 缩放/语言完整性 | 200% 缩放、zh/en、伪本地化下关键字段不截断 | 100% 关键字段 | D11/D12 |

**判读规则。** 任何指标未达标不得用“用户会习惯”解释；优先修交互，其次调阈值。误批率与打断频率冲突时，安全优先。

### 12.2 自动化测试

| 层 | 内容 | 门禁 |
|---|---|---|
| 单元 | reducer 幂等、seq gap、未知 kind/枚举、pending 状态、CAS 冲突映射 | 每次提交 |
| 协议回放 | 录制/构造 JSONL：snapshot、delta、重复、乱序、截断、超 8MiB、未知字段；`kiana-json` golden；Rust/TS 同一 fixture 断言字段名/类型/键序 | 每次提交 |
| 对象矩阵 | 脚本从 `ui-contract.md` §1 抽取对象名，与 D3.1 每行、§10 模块表及未接入登记比对；缺行或存在无后端来源的可点按钮即失败 | 每次提交 |
| 宿主生命周期 | 启动/崩溃/退避重启/进程组清理；`CancellationToken` 关停；`SessionWriterLease` 双写拒绝；令牌不落 renderer/日志 | 每次提交 |
| 组件 | Playwright + 固定字体；1440/1024/960、200% 缩放、窄宽；截图基线 | 每次提交 |
| 双端语义 | 同一 fixture 下 TUI insta 快照与桌面 DOM 断言共享语义字段；terminal-size 矩阵复用模块 30；ack 三套语义不互推（M29） | 每次提交 |
| E2E | tauri-driver/WebKitWebDriver `[未核实]`：先在 S1 spike 验证；可用则启动真实 host（临时数据目录）走建 Work→决策→审批→回执→验收、杀 host、重连；不可用则退化为 host 协议回放 + 组件测试 + 手工 E2E 清单 | 每日/发布前 |
| 多端竞态 | 桌面 + TUI 双客户端：同时审批/验收/切焦点；断言单赢家、失败端显示 current | 每日 |
| 安全 | CSP 负测、错误窗口调用命令、深链 fuzz、token 泄漏扫描、预览沙箱逃逸用例 | 发布前 |
| a11y | axe-core + 手工 NVDA/Orca/VoiceOver 清单 | 发布前 |
| i18n | 伪本地化 +30%、键覆盖率、缺键回退 | 每次提交 |
| 性能 | 参考机 p95 预算；首屏、滚动、delta 合帧、内存 | 夜间/发布前 |

**不做的验证。** 不用“单元测试总数”替代真实入口 E2E（L51）；不用手工截图替代可重复基线；不在低配共享 CI 上硬判性能，改为参考机夜间任务并保留趋势。

### 12.3 评估边界

自动化测试证明机制正确（幂等、CAS、恢复），不证明交互有效；可用性指标证明交互，不证明长期习惯。两者都通过才可宣称“Work 在桌面可用”，且必须附带真实入口证据与版本号。

## 13 未决风险

| # | 风险 | 概率/影响 | 缓解 | 早期信号 |
|---|---|---|---|---|
| 1 | WP21 视图协议缺失或不稳，桌面只能造假数据 | 高/高 | S1 先冻结最小 snapshot，契约先行；缺字段登记 gap，不做前端拼凑 | 同一字段两端解释不一致 |
| 2 | Tauri/WebKit 平台差异：Wayland 置顶、全局热键、托盘、输入法 | 高/中 | 启动探测 + 显式降级 + 等价入口；S6 先 spike | 热键注册失败率、置顶无效报告 |
| 3 | 富审批与完整 payload 加剧自动化偏倚，或本地展示节流埋掉阻塞项 | 中/高 | 安全默认、二次确认、`blocking` 例外（不受节流）、误批率评测 | 审批时延 <2s 且 Allow 占比异常高 |
| 4 | 双端并发的焦点/审批/验收竞态导致重复或丢决定 | 中/高 | 单写者/CAS/租约；双端竞态测试；冲突必须可见 | conflict 日志、重复 idempotency_key |
| 5 | 长会话、大 diff、图片/PDF 导致内存与滚动失控 | 中/中 | 虚拟化、2MiB diff 上限、预览上限、精简模式 | p95 帧、内存曲线 |
| 6 | webview/深链/更新器/sidecar 令牌的安全缺口 | 低/高 | CSP、按窗口 capability、令牌不进 renderer、签名与回滚、负测 | 安全扫描告警、异常 IPC 调用 |
| 7 | a11y/i18n 后补导致返工与文案漂移 | 中/中 | 从 S1 建 message catalog、a11y 验收进 S7 前置 | 缺键率、axe 告警增长 |
| 8 | 桌面与 TUI 语义漂移 | 中/高 | 跨面差异表 + 共享 fixture + 契约测试 | 同一对象两端文案/状态不同 |
| 9 | 本地快照缓存泄露敏感 Work 内容 | 低/高 | 最小缓存、加密盘、可清除、不含审批正文 | 缓存审计发现敏感字段 |

**风险排序。** 1、2、3 为最高优先级；风险 1 决定项目是否“真能用”，风险 2 决定平台承诺是否可信，风险 3 决定审批是否安全。

## 14 参考

标签说明：`[opened-source]` 本次实际打开并读取；`[existence-checked]` 本次仅确认文件存在，具体行号来自审计记录；`[转引]` 未由本模块独立打开原文；`[unverified]` 未取得一手来源，只作产品观察，不用于量化结论。

### 14.1 本工作区文档（实际打开）

1. `/tmp/kplan/wf-ui/ui-contract.md`：§1 对象表、§2 操作、§3 R1–R102、§5 M1–M30、§4 snapshot/envelope。`[opened-source]`
2. `/tmp/kplan/wf-ui/audit-desktop.md`：IA、窗口与能力、a11y、i18n、性能、安全、参考项目表。`[opened-source]`
3. `/tmp/kplan/wf-ui/audit-work.md`：§4.6 qwen desktop、§6 桌面结论。`[opened-source]`
4. `/tmp/kplan/wf-ui/audit-protocol.md`：§2 替换项、§3 弱点（空态、结构化错误、断线、离线、限额、能力协商）。`[opened-source]`
5. `/tmp/kplan/wf-ui/code-tui-host.md`：真实路径与行号（event_feed、rpc_mode、rpc_types、work_store、verify、approval_broker）。`[opened-source]`
6. `/tmp/kplan/work-design/modules/30-tui-work-interaction.md`：D1–D12 与 §4 论文转引。`[opened-source]`
7. `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`：L7、L13、L14、L16–L19、L24、L51。`[opened-source]`

### 14.2 参考项目源码（本地 `reference_project/`）

1. qwen-code：`packages/desktop/src-tauri/src/runtime.rs:17-21,69-101,130-134,143-157`；`main.rs:166-178,203-235,743-755,780-806`；`tauri.conf.json`；`capabilities/bootstrap.json`、`web-shell-external-url.json`。`[opened-source]`
2. hermes-agent：`apps/desktop/electron/quick-entry.ts:1-55`、`hud-overlay.ts:1-60`、`hud-snap-shortcut.ts:1-60`、`hud-hyprland.ts:1-45`；`main.ts:13125` minimizeToTray。`[opened-source]`
3. opencode：`packages/app/src/shell/titlebar/inbox-list.stories.tsx`、`session/requests/permission-machine.ts`、`session/requests/session-permission-dock.tsx`、`shell/commands/keymap.ts`、`shell/notifications/coordinator.ts`、`shell/notifications/focus-lock-machine.ts`、`runtime/i18n/language.tsx`。`[existence-checked]`
4. ClaudeCode：`src/components/VirtualMessageList.tsx`、`StructuredDiff.tsx`、`DesktopHandoff.tsx`。`[existence-checked]`
5. codex：`codex-rs/app-server-protocol/src/protocol/common.rs`、`codex-rs/app-server-protocol/src/export.rs`、`codex-rs/app-server-protocol/src/experimental_api.rs`。`[existence-checked]`
6. goose：`ui/desktop/src/i18n/index.ts`、`ui/desktop/src/components/SessionIndicators.tsx`。`[existence-checked]`

### 14.3 论文与 DOI（均转引模块 30 §4，本模块未独立打开原文）

- Horvitz et al., CHI '99, DOI 10.1145/302979.303030, pp.159-166。`[转引]`
- Mark, Gudith & Klocke, CHI '08。`[转引]`（“23 分钟”已纠正，不采用）
- Fitz et al., Computers in Human Behavior 101 (2019) 84-94, DOI 10.1016/j.chb.2019.07.016。`[转引]`
- Bansal et al., arXiv:2006.14779。`[转引]`
- MAST, arXiv:2503.13657。`[转引]`
- Scaling Agent Systems, arXiv:2512.08296 v3。`[转引]`
- The Complexity Trap, arXiv:2508.21433。`[转引]`
- Semantic Context Handoff, arXiv:2611.24357。`[转引，自报结果]`
- TRACE, arXiv:2609.33517。`[转引]`
- ImpossibleBench, arXiv:2510.20270。`[转引]`
- Agentless, arXiv:2407.01489。`[转引]`

**引用限制。** 上述卷期、页码与百分比均按模块 30 的转引保留；本模块未回查原文，正式对外引用前必须逐条复核。若复核不一致，以原文为准并修正本文，不得保留推测数字。

### 14.4 明确未取得一手来源

- dots/Grok 类常驻助手的具体尺寸、快捷键、浮层行为与“永不打断”说法：`[unverified]`，本文只用“常驻入口 + 单一助手体感”这一产品原则（PR9），不引用任何数字。
- Tauri 2 多窗口在 Windows/macOS/Wayland 的置顶、热键、托盘一致性：本仓库未实测，`[unverified]`，列入风险 2 与 S6 spike。
- opencode/ClaudeCode/codex/goose 的行号：来自审计记录，本次只做存在性核对，`[existence-checked]`；引用具体行号前需以当前仓库版本复核。
- “23 分钟恢复”说法：已按模块 30 纠正，不采用；本文只引用 Mark 的实验条件与 p 值。
- Altmann & Trafton (2004) 与 JAMIA 自动化偏倚综述：模块 30 只给作者/结论、无可核查标题或 DOI，本模块无法定位原文，已从 §4.1 与 §14.3 删除；相关设计含义仅作为机制假设保留（§4.2 第 3、4 条）。

