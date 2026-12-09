# 30 Work 交互面：TUI

> 状态：设计稿（2026-11-27）。上游契约：`/tmp/kplan/wf-ui/ui-contract.md`（R1–R102、M1–M30）。
> 本文只描述终端形态；桌面形态见模块 31。文中所有“完成”都必须落到 L1–L4 四层之一。

## 1 职责与边界

**定位。** TUI 是 Work 的一个**前台客户端**，不是 Work 的宿主。Work 的身份、生命周期、账本、审批、验收都在 daemon 侧（模块 02/05/07/15/16/19）；终端只做三件事：把 03 前台协议投影成可读界面、把用户操作转成带 `expected_revision` 与 `idempotency_key` 的命令、把结果和拒绝原因如实显示。R8 规定客户端不得回写权威状态；R99 规定序号/水位与 `kiana-json` 编码；截止时间只读服务端 `deadline_at`。R25 的交付物 lease（10min/60s）只属于交付物行，不用于焦点、审批或验收。

**负责。**

1. 工作台信息架构：会话主区、Work 状态带、收件箱、覆盖层，以及默认视图与降级形态（D1/D11）。
2. 四层完成语义的终端表达：L1 Run 终态、L2 Receipt、L3 Verdict/GateOutcome、L4 Work 生命周期，绝不合并成一个“完成”（D2，R1/R11）。
3. 15 类前台对象的默认形态、展开形态、操作与来源（D3）；契约 §1 其余对象按 D3A 的入口矩阵登记。
4. 注意力分级与中断呈现：收件箱、ReturnView、审批卡、通知（D4/D6/D10）。
5. 焦点、多端与 focus lease 的终端侧（D5）。
6. 空态、错误、断连、恢复，无障碍、i18n、窄终端与 SSH/tmux 降级（D7/D8/D11）。
7. 性能预算、scrollback、复制模式与长列表（D9）。

**不负责（逻辑由上游负责，呈现与入口仍在本模块）。**

- 审批、通知、上下文编译、事实版本、验收判定、多 Work 组合、身份与凭据的权威状态机分别由 19/27/12/13/16/28/24 持有；TUI 必须提供其只读呈现与契约允许的操作入口（见 D3/D3A），不得以“不负责”为由省掉界面。
- 不执行副作用。所有 approve/deny/accept 都是命令，执行结果是另一条事件；R76 要求界面区分 `ApprovedPendingExecution` 与 `Executed`。
- 不做乐观 UI。本地只允许附加 `pending` 标记（§8.1 `PendingWriteView`），不改变对象的权威状态、计数与排序（R8）。

**与模块 31（Desktop）的分界。** 两者共用 `ui-contract.md` §1 的对象语义与同一份 wire 类型（唯一定义在 `kiana-session-core/src/work_protocol.rs`，见 §11.2 S1），各自做本地投影，不共享渲染代码。TUI 键盘优先、可无颜色、可无 alt screen、对字符宽度敏感；Desktop 有鼠标、富文本 diff、系统托盘与多窗口。31 负责窗口、托盘、深链落地；30 负责终端。任何只在一端实现的对象形态都必须按 §9.1 的 P01–P18 与五个代码登记，不得默默降级。

**工程约束。** 主程序单线程 `LocalSet`，`kiana-tui` 与 `kiana-interactive` 内大量 `!Send` 状态；取消沿调用链显式传 `CancellationToken`；协议与落盘 JSON 走 `kiana-json`；不升级依赖，新增依赖须同步 `ARCHITECTURE.md` 附录 A；tauri 依赖不进根 workspace。终端写入失败可以忽略（`crates/kiana-tui/src/terminal.rs` 的 `ProcessTerminal`；`lib.rs:85` 的文档说明失败可忽略），但界面必须能感知断连并重建，不能假设写成功。

**非目标。** V1 不做自然语言自动切换 Work（模块 03 D6 只允许显式 `/work use`）；不做多 Work 并排监看；不做鼠标拖拽；不默认开启内嵌图片或 OSC 52；不在 TUI 内直接执行工具副作用。

## 2 用户原始想法与扩展

来源：`/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`（2026-11-26，用户直接表述整理）。

> 第 7 行：“用户感觉一直在和同一个助手说话；系统实际围绕可持续的 Work 组织执行。Work Agent 像 PM，只负责思考和指挥，按需组队；子 Agent 干活、拿证据，上下文构建器只给 PM 当前决策需要且仍然有效的信息。”

含义：**前台必须仍是一条连续对话**。TUI 不能因为引入 Work 就变成项目管理系统或工单台；用户不必学习“切模式”，“换角色”。但“同一个助手”只是体感，底下必须是可核对的对象：PM 的决策、Worker 的回执、证据、事实版本、验收结论。

> 第 19 行：“不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用。”

含义：TUI 是**验收 Work 是否真能用的入口之一**，不是完成度装饰。若 TUI 只能看见 Run 文本、看不到回执与验收，则 Work 在终端上不可用。这与 OVERVIEW 中 WP15 的改造方向一致：`/work` 只读面板与收件箱，展示 Unknown/Unverified，不宣称完成。

> 第 51 行：“聚焦真实 CLI/TUI/RPC 入口和硬门禁；不能用历史回归总数替代这些真实入口证据。”

含义：本模块的评测必须走真实入口（真实 TUI 事件循环、真实 RPC、真实 daemon 快照），不能用单元测试数量替代；S1–S6 每一阶段都要有可从终端复现的验收脚本。

> 第 16–17 行：“Work Agent 只用于思考和指挥……它自己来决定需要多少员工，怎么安排，特别复杂的项目，可以考虑让 Sub-PM 管局部。”

含义：TUI 默认**不展示 Worker 的内部循环**。用户看到的是 PM 的决策、资源变化、回执摘要与需要人的节点；想看细节必须显式下钻。Sub-PM 是 Work 树的一层，不是另一个聊天窗口。

**由此得到的四条交互原则。**

1. **对话不变，对象可见。** 主输入框永远在；Work 对象以结构化卡片进入同一条时间线，并可在工作台按对象浏览。
2. **PM 不出现在聊天里假装是用户。** PM 的发言带角色与决策编号；PM 不能代替用户做验收，也不能给自己盖章（R89）。
3. **完成必须分层。** “Run 结束”“回执已交”“验收通过”“Work 关闭”是四个不同事实，终端用固定词汇区分。
4. **人只处理需要人的事。** 默认只把阻塞审批、澄清问题、失败升级、需复核事实放进收件箱；其余进度合并成摘要（D4）。

## 3 业界与开源怎么做

以下均指本机 `reference_project/` 中实际打开的文件；只抽取与终端 Work 界面有关的做法，不把其他产品的业务模型当成 Kiana 的规范。

**Codex TUI（Rust，最接近的终端宿主）。**

- 侧栏标签：`codex/codex-rs/tui/src/sidebar_tab_strip.rs:1-4` 明确“空间不足时保持选中标签可见、在最右侧保留 add 按钮，标签之间留一列不可点击的间隔”，且绘制与命中测试共用同一批可见单元（`:68-98`）。可借鉴：Work 切换条必须保证**当前 Work 永远可见**，不能因候选过多把当前项挤出屏幕。
- 审批覆盖层：`codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs:317-342` 把审批做成选择视图并给出 `open_fullscreen` 提示；`:562-576` 在快捷键处理中先处理“打开全屏”，与列表选择正交。可借鉴：长命令/长绑定的审批必须有全屏形态，且全屏键不依赖当前高亮行。
- 屏幕阅读器：`codex/codex-rs/tui/src/screen_reader.rs:1-11` 用宿主一次探测的完成标记决定动画默认值，探测有超时（`DETECTION_TIMEOUT = 450ms`），探测失败不阻塞启动。可借鉴：无障碍自动探测必须可超时、可覆盖、失败降级。
- 终端 resize：`codex/codex-rs/tui/src/transcript_reflow.rs:1-13` 说明 scrollback 由终端拥有，宽度变化需要按内存中的 transcript 单元重排（去抖 75ms，`:18` 附近常量）。可借鉴：Workbench 退出 alt screen 后不能假设旧行仍对齐；提交到 scrollback 的行要么可重建，要么明确标记不可重排。

**Gemini CLI（TS，线性布局与注意力）。**

- `gemini-cli/packages/cli/src/ui/layouts/ScreenReaderAppLayout.tsx:18-47`：屏幕阅读器布局把 Notifications、Footer 放在主内容之前/之后，主区 `overflow="hidden"`，宽度 90%，并挂 flicker detector。可借鉴：无障碍模式用**固定语义顺序**（全局通知 → 页脚 → 主内容 → 对话框 → 输入），而不是视觉分栏。
- `gemini-cli/packages/cli/src/ui/utils/pendingAttentionNotification.ts:17-45`：把“待确认工具、命令确认、认证同意、权限确认、扩展更新、循环检测”等来源归一成一个待注意力对象，并保留 key。可借鉴：一个设备同一时刻只允许一个 Active 覆盖层，其余排队，避免多个弹窗互相覆盖。

**opencode（TS，注意力与事件流）。**

- `opencode/packages/tui/src/attention.ts:56-63` 的 `normalizeText` 去 ANSI、折叠换行、删控制字符、按码点截断；`:134-147` 对 message/title 分别 clamp。可借鉴：终端通知的标题/正文必须先清洗再截断，且按 Unicode 码点而不是字节。
- `opencode/packages/tui/src/attention.ts:78-83,138-161`：`focus === "unknown"` 时跳过桌面通知，但声音仍可能播放；聚焦时只跳过桌面通知。**不照搬**：终端焦点检测在 tmux、SSH、远程 IDE 下不可靠，Kiana 以服务端 `DeliveryLevel`、`claimed_by` 与服务端截止时间为准，终端焦点只作为一个弱提示。
- `opencode/specs/v2/event-stream-architecture.md` 的 Delivery Law：每条连接独立有限滞后预算，超限只终止该连接，发布与健康连接继续；每连接队列容量 4096，溢出不阻塞其他订阅者。可借鉴：TUI 掉队只影响自己，daemon 不为单个终端放慢事件。

**Goose Desktop（审批按钮语义）。**

- `goose/ui/desktop/src/components/ToolApprovalButtons.tsx:8-26` 定义 `allowOnce / alwaysAllow / deny / allowedOnce / alwaysAllowed / denied / deniedOnce / cancelled / staleApprovalRequest` 等文案。可借鉴：**过期审批必须有自己的可见文案**，不能把 stale 当成普通错误；但 Kiana 的“总是允许”必须走 StandingGrant（R79），不能只是一个按钮。

**Claude Code（通知队列与离开摘要）。**

- `ClaudeCode/src/context/notifications.tsx:1-30`：通知有 `priority: low|medium|high|immediate`、`invalidates`、`fold`、`timeoutMs`。可借鉴：同一 key 合并、被新通知失效的旧通知立即清除；这与 27 模块的进度合并（30s/5min、最多 20 条）一致。
- `ClaudeCode/src/hooks/useAwaySummary.ts:80-110`：终端失焦后延迟生成离开摘要，聚焦时中止在途请求。可借鉴：用户离开再回来时应给“这段时间发生了什么”的摘要；但 Kiana 的摘要是**账本派生**，不额外调用模型（与 ReturnView 的零模型调用一致）。

**共同缺口。** 上述产品都是“单会话 + 工具审批”的聊天壳：没有 Work 账本、PM 决策编号、Receipt/Evidence 版本、三态验收、Sub-PM 树、预算账本与记忆候选。因此对象形态必须自行设计（见 D3），只借布局、降级与交互细节。

## 4 研究证据

本模块不是“终端 UI 研究综述”，只列能改变设计取舍的证据。数字来自 OVERVIEW 与模块 04 的已核对条目，按条目在 §14.4 标注来源；未逐字复核的条目标“置信中”。

### 4.1 支持本设计的证据

| 证据 | 与本设计的关系 | 置信度 |
|---|---|---|
| Horvitz CHI '99 混合主动交互（DOI 10.1145/302979.303030，pp.159-166） | 人的注意力有成本，打断时机应按用户状态与任务紧急度决定；支持 D4 用确定性规则分级、把非阻塞事项推迟到自然断点 | 高（模块 04 已核实） |
| Mark/Gudith/Klocke CHI '08 中断研究 | 被中断后恢复原任务有显著成本；支持“收件箱批处理 + 断点呈递”，而不是每到一条进度就打断。原文没有“23 分钟”这一常见说法；该文邮件长度数据为 Baseline 31.49 / Same 29.17 / Different 30.16，B 与 D 的差异 p<.15 | 修正后引用，高 |
| Bansal et al. CHI 2021（arXiv:2006.14779） | 解释能帮助人形成“适当依赖”；支持 Receipt/Evidence 默认可见、审批卡展示理由与不确定性 | 高 |
| MAST（arXiv:2503.13657，1,642 条 trace、7 框架、14 种失败模式，占比 44.2/32.3/23.5） | 多 Agent 失败大量来自协调、验证与终止判断；支持把 PM 决策、回执、验收分层显示，而不是只显示最终答案 | 高（OVERVIEW 核实） |
| Complexity Trap（arXiv:2508.21433） | 多 Agent 编排的协调与 token 开销可能超过收益；支持默认隐藏 Worker 细粒度进度、把注意力当预算 | 高 |
| Scaling Agent Systems（arXiv:2512.08296 v3，260 组配置、6 benchmark、R²=0.373/0.413，效果区间 +80.8% 至 −70.0%） | 任务可分解性与验证独立性决定收益；支持界面显式展示“独立验证”和成本，而不是把更多 Agent 当成更好 | 高 |
| When Retrieval Hurts（arXiv:2605.14478，过期事实 15/17、13/17 正确；仅当前事实 0/17；无检索 1/17） | 过期事实比没有事实更危险；支持事实卡显示版本、`needs_review` 与失效原因 | 中（样本小） |
| ImpossibleBench（arXiv:2510.20270，54%→9%） | 模型会“假装完成”；支持在 TUI 中把 Unverified 作为一等状态，禁止用“完成”字样 | 高 |
| Semantic Context Handoff（arXiv:2611.24357，80.0→86.9 Pass@1，token −43%、wall clock −41%） | 结构化交接包能降低重述成本；支持 handoff 卡与 ReturnView 的“继续/改道/关闭” | 中（作者自报，单一系统） |
| TRACE（arXiv:2609.33517，VIA 92.6–98.3%、IIR 98.4–99.5%、CUPMem 3.99× tokens） | 证据与适用版本可显著改善验证；但记忆/证据机制有 token 成本，支持“默认折叠、按需展开” | 中（口径见 OVERVIEW） |

### 4.2 反面证据与限制

- **Bansal 等同时发现解释可能诱发过度依赖**，尤其解释不完整时。应对：Receipt 与审批卡必须同时显示“未知/未覆盖”，不允许只给结论；D3 中 `Unknown` 与 `Unverified` 永远单独成行。
- **Mark 等的中断研究主要来自邮件/知识工作场景**，外部效度有限；不能据此断言“任何终端通知都有害”。应对：D4 以本产品的打断率指标验证，而不是把文献当硬结论。
- **Fitz et al. CHB 101 (2019) 84-94（DOI 10.1016/j.chb.2019.07.016）** 的修正结论是：n=237、每天 3 次通知、压力下降；其他结果不支持。说明“少而可控的通知”未必有害，支持“默认聚合、只对阻塞事项立即呈递”。
- **Semantic Context Handoff 是作者自报的系统级对比**，不能证明 handoff 卡这一 UI 形态本身有效；本设计把它当作“值得验证的假设”，在第 12 节设 A/B 对照。
- **Agentless（arXiv:2407.01489，96/300=32.00%，$0.70）** 说明简单流水线在部分任务上成本更低；这是对“复杂编排 UI”的反证：如果 PM/Worker 结构没有带来验收率提升，再精美的树也只是装饰。第 12 节因此把“独立验收率/误判完成率”设为主指标，而不是界面信息量。

### 4.3 对设计的净结论

1. 默认低噪音、断点批处理（D4/D9）。
2. 任何结论旁边必须能展开证据与未知（D3/D6）。
3. 完成语义必须分层且用固定词汇（D2）。
4. Work 结构本身要接受成本与收益检验，界面不能替代产品价值（第 12 节）。

## 5 设计决策

决策编号 D1–D12。每条含**决策 / 理由 / 依据 / 反面证据与应对 / 被否决的备选**。D3 的对象矩阵单列两段。

### D1 信息架构与默认视图

**决策。** TUI 有两种形态，默认不是全屏工作台：

- **内联模式（默认）**：保留当前 `kiana-interactive` 的主屏与 scrollback；顶部一行 Work 状态带（无 Work 时显示“无 Work”），会话时间线中插入结构化卡片，输入框常驻。不进入 alt screen。
- **工作台模式**：用户按 `F2` 或执行 `/work board` 才进入 alt screen，布局为“左：Work/收件箱；中：会话与时间线；右：义务、预算、证据入口”。退出 `F2`/`Esc` 回到内联模式，原 scrollback 与输入草稿不变。

`F4` 打开收件箱（内联覆盖层或工作台左栏），`F5` 打开审批中心，`F6` 证据、`F7` 预算等只在工作台中有意义时可用。

**理由。** 用户要的是“一直在和同一个助手说话”，默认切到全屏看板会破坏对话连续性；alt screen 还会吞掉终端 scrollback，影响复制、屏幕阅读器与 SSH 断线恢复。工作台是“需要盘点时”的显式工具，不是日常主界面。

**依据。** 用户原话第 7 行；`audit-tui.md` N-3/N-4（旧计划缺少布局断点、审批全屏化）；Codex 的侧栏标签与全屏审批都只在需要时出现（`sidebar_tab_strip.rs:1-4`、`approval_overlay.rs:317-342`）。

**反面证据与应对。** 全屏工作台能显示更多对象，内联模式在 120 列下会拥挤。应对：内联模式只保证“当前 Work + 收件箱计数 + 最近一条义务”，其余用 `F2`/`/work status` 展开；80 列以下自动退化为单列（D11）。若用户连续两次打开工作台，可在配置中记住“启动即工作台”，但不作为默认。

**被否决的备选。** ① 默认三栏全屏：破坏 scrollback 与对话体感。② 纯聊天、所有 Work 对象都用斜杠命令：不可浏览，违背“对象可见”。③ 独立 `kiana-work` 二进制：多进程状态同步成本高，且用户仍需回到会话。

### D2 持久对话与 Work 状态共存；四层完成语义

**决策。**

1. **一条会话流，Work 是附加透镜。** 会话消息、PM 决策、回执、问题、证据摘要都进入同一条时间线；每张卡片带 `work_uid` 与对象 id。切换 Work 不新建会话，只切换透镜与右侧面板；`view_pin` 按 03 D8 只记三件：哪个面板在前台、滚动位置、折叠/展开状态。
2. **四层固定词汇，禁止合并（枚举只在 §8.1 定义一次，本处只引用）。**
   - L1：按 §8.1 `RunStateView`：`Pending | Running | AwaitingApproval | Terminal(Success | Failed | TimedOut | Cancelled | Interrupted)`；Success/Failed/Interrupted 各有独立词，不合并为“已结束”。
   - L2：`回执：Completed | Partial | Failed | Cancelled | Interrupted`，并注明“回执不是验收”（R65）。
   - L3：`验收：Passed | Failed | Unverified` + `GateOutcome` 五值；`StaySubmitted` 不得显示成拒绝（R70）。
   - L4：按 §8.1 `WorkLifecycleView`：`Open | Running | AwaitingApproval | Submitted | Accepted | UserAcceptedUnverified | NeedsManualReconciliation | Rejected | Closed | Archived`，未知落 `Unknown`；快照测试断言 D2 与 §8.1 的枚举集合相等。
3. **状态带只放一行摘要**：`w-8f3a 计费 v2 · RUNNING · 回执 Partial · 验收 Unverified · 待你 1`。任何一层缺失就显示“未知/未提交”，不省略字段。
4. **卡片进入 scrollback 的时机**：Receipt 提交、Verdict 产生、Work 生命周期变化、用户显式展开证据时。流式 token 与 Worker 心跳只在内联活动区，不写入 scrollback。

**理由。** 四层若合并，最常见的误读是“Run 结束 = 任务完成”。R1/R11 明确禁止；用户原话强调 Work 必须真的可用，而不是有个入口。固定词汇还能让快照测试稳定。

**依据。** `ui-contract.md` §1.1、R1/R2/R11/R65/R70；模块 15（Receipt/Evidence）与 16（验收）的定义；ImpossibleBench 的“假装完成”证据。

**反面证据与应对。** 四行状态对窄终端太多。应对：状态带按优先级截断（L2/L3 永远保留，L4 用颜色+符号在 60 列以下省略文字），完整值在 `/work status` 与工作台右栏可见；绝不把“未验收”截掉。

**被否决的备选。** ① 单一“完成/未完成”布尔：违反 R1。② 只显示 Receipt、不显示 Verdict：用户会把 Partial 当失败或把 Completed 当验收。③ 为 Work 单独开一个聊天窗口：割裂对话，且 PM/Worker 消息会重复。

### D3 对象呈现矩阵（十五类）

统一规则：默认形态必须能在 80×24 下只读呈现；展开形态才允许全屏或分页；操作必须显示“是否需要服务端 CAS/幂等键”；来源列给出规则号（R）与模块（D/数字）。未知字段显示为 `unknown`，不得省略。

| 对象 | 默认形态 | 展开形态 | 操作 | 来源 |
|---|---|---|---|---|
| PM 决策 | 时间线一行：`PM 决策 D-14 先结算后退款 · 理由摘要`，带决策 id 与 `DecisionState` 7 值（Proposed/Ready/Executing/Done/NeedsReview/Superseded/Abandoned） | `v`：完整理由、备选、影响范围、关联计划节点、`graph_rev+graph_hash` | 查看、引用到输入框、改道（用户指令，非编辑 PM 文本）、`/work decisions` 过滤 | R13/R15、模块 05 |
| 计划与前沿 | 状态带 `计划 3/7 节点 · 前沿 2`；工作台右栏列出当前前沿节点；标题带 `graph_rev+graph_hash` | 全屏树/列表：PlanDocument 与 PlanGraph 双表示（断言同 revision 同 hash）、节点状态/依赖/对应 Work/Run/Receipt；分页展开 | `plan diff`、`plan approve`/`plan reject`（提交 `graph_rev+graph_hash` CAS）、`plan force-accept`（仅 `max_revisions=8` 时返回合法修订 + degraded）、下钻单节点、查看批准版本 | R13/R15/R18、模块 05/06/10 |
| Receipt | 卡片头：`回执 rc-31 · ReceiptStatus Partial · W2 · 结论一行`；Verdict 与 GateOutcome 不并入回执 | 12 字段全量、变更统计、提交哈希、证据列表、未知项、适用版本；另列 `Verdict Passed/Failed/Unverified` 与 `GateOutcome` | 展开证据、请求补验（reprove）、证据 Stale/Missing 只读展示、复制定位 | R65/R66、模块 15/16 |
| 证据句柄 | `e-91f2 · 测试日志 12.4KB · CaptureStatus Complete · 采集 09:22`，默认只显示定位与摘要 | 分层读取：摘要（≤4KiB）→ 选中段（≤64KiB）→ 分页原文（32KiB/页）；显示 Manifest 引用、内容哈希、只读标识；LegacyEvidence 永久 `Unverifiable`，不可提升 | 打开、复制 content-addressed 定位、作为验收依据引用、显示 Stale/Missing（只读）；明确“证据判定 ≠ 验收决定” | R66/R67/R68、模块 15 |
| 事实状态与 needs_review | 事实行：`f-3 · 退款接口有幂等键 · v4 · 置信中 · 待复核`；失效事实带删除线与原因 | 版本历史、来源证据、失效原因、`UnknownReason`、复核建议与影响面 | 标记已复核、请求重查、`correct`/`invalidate`（FactVersion 命令，带 revision CAS）、查看依赖该事实的决策 | R55/R56/R57、模块 13 |
| 验收三态 | 状态带与卡片：`Verdict Unverified · Gate StaySubmitted`；三态各有独立词与符号；`AcceptanceKey` CAS | 验收包：标准逐条、证据映射、Findings P0–P3、ReasonCode、Decider、R72 TTL（7d/24h/72h，超时进入 NeedsManualReconciliation）；交付物 lease（10min/60s）只在交付物行显示并标 R25 | 提交验收（由 gate 判定）、请求重验、用户接受未验证（仅当 Verdict=Unverified，二次确认并记录用户与时间）、关闭、人工对账 | R2/R11/R70/R71/R72、模块 16 |
| 收件箱 | 状态带角标 `箱 3`；`F4` 打开列表，按 InboxItem 的 `(read, kind, created)` 本地稳定排序 | 全屏列表：kind（Receipt/Failure/NeedsUser/Approval）、阻塞、截止、来源 Work、`dedup_key`；已读与 ack 分开，Acted 单独显示 | 打开、`inbox.read`（已读）、`inbox.ack`（确认）、跳转来源对象；批量 Reject 只在审批中心提供 | 03 D5、R93、M29、模块 03/04/27 |
| ReturnView | 回到终端时按契约四段：①回执（`unseen_receipts` 列表）、②未完成义务（`acceptance` 列表）、③环境差异（`work.evidence_staleness` + 证据 `observed_version`，经 `detail.read kind=evidence` 下钻）、④未决事实（`stale_facts` 列表）；`objective`/`last_decision` 只作上下文；**零计数、零摘要、零 model token**：禁止 `unread_count/receipt_count/stale_count/budget_delta/since_you_left`，禁止「离开期间 N 件事」文本；UI 如需数量只对收到的列表本地 `len()` | 展开只读详情与来源版本；候选 Work 只以 FocusCandidate 预览，点击仅预览，不内嵌候选列表 | 续跑（唯一主动作）；查看全部（只读跳转）；忽略（本地，不上行）。改道/关闭在进入 Work 后由 `takeover(continue/redirect/close)` 承担 | 03 D5/D8、04 takeover、M29、WP21 §6.7 |

| 对象 | 默认形态 | 展开形态 | 操作 | 来源 |
|---|---|---|---|---|
| handoff 包 | 切换/恢复时一条摘要卡，严格按 04 D6 一分钟视图五段：状态/严重度、摘要、待办、风险、下一步 | 全量 `HandoffPacket`：done/not_done/risks/next_actions/unknowns/evidence/assumptions/do_nothing/source_version/receiver_synthesis，可展开到证据定位与适用版本；不内联原始 transcript | 接受并继续、只读查看、拒绝并留在原 Work、请求澄清（04 定义） | 04 D6、模块 03/07 |
| 审批卡 TTL/CAS | 覆盖层卡片：动作、目标、可逆性、风险、`剩余 04:12`、`[a]允许一次 [A]本 Work 内允许 [d]拒绝 [v]绑定`；绝不自动批准 | 全屏：ApprovalBinding 十六字段、完整命令/diff、SecretUse 目的、策略与 grant、决策 CAS 版本；另含 `[r]撤销 StandingGrant`、`[e]改参`（重新校验 binding，原审批失效）、`[w]wait`、`[R]restart`（仅 Failed/OutcomeUnknown）、`[f]FullAccess`（强确认、不默认）、subagent proof（只读，越权拒绝）、auto-review（高风险禁用）、violation 查看 | AllowOnce / AllowAlways（创建 StandingGrant，同 principal、TTL 上限）/ Reject / 查看绑定（只读）/ 暂停（跳转调度面，不进 decision）；批量仅 Reject 且限当前页 | R76/R77/R78、M13、模块 19/25 |
| 记忆候选 | 收件箱一类：`记忆候选 m-5 · 项目约定：结算测试需跑 nextest · 来源 3 条` | MemoryEntryV2 的 trust/status/applicability/validity；来源证据；与现有记忆冲突；Quarantined 明确标“不注入” | 接受（`memory.candidate.promote`）、拒绝（`memory.candidate.discard`）、编辑后接受、三种删除（TombstoneV2/DeletionReport；v3 无 `memory.delete`）、查看 why/diff/export、grant | R84/R85、模块 17 |
| 预算账本 | 状态带 `预算 62% · effective_remaining …`；0.5/0.8 告警变色 | 分项：PM/Worker/验证/工具；四级配额、`effective_remaining` 取最紧祖先及来源、15% 验证预留、degradation 0–6、Unpriced/price_version、Reservation TTL 120s 与 Settled/Released；`BudgetBlocked` 四动作（TopUpTemporary/TopUpPermanent/AcceptPartial/Wait）及 AcceptPartial→Unverified 后果 | TopUp/释放 reservation/AcceptPartial/Wait（带 CAS 与权限）；暂停不在预算面，走独立 `run.pause` | R44–R49、模块 11 |
| CompileReport | 一行元数据：`Compile 12.4k tok · 候选 18 · 纳入 9 · 丢弃原因 2` | 仅元数据视图：来源类别、裁剪原因、版本、`CompileReport` 字段；不展示被丢弃的原文内容 | 查看某条纳入/丢弃原因、请求更宽上下文（受 R54 限制）、固定/排除某来源 | R52/R54、模块 12 |
| Sub-PM 树 | 状态带 `Sub-PM 0/1 · 最深 1 层`；工作台可折叠树 | 一层子 Work 树：子目标、状态、回执、预算、能力收窄；每层最多显示，超出分页 | 下钻子 Work（只读）、停止子树（需确认）、查看委派契约；子 Work 不进入焦点列表 | R21/R22/R23/R24、模块 07 |
| 通知 | 终端内 toast/状态行摘要；`F4` 里作为一类条目；OSC 9 仅在支持的终端且开启时 | 通知详情：固定模板字段、来源 Work、投递级别、Seen/Dismissed/Acted 分开显示、后续升级计划 | 打开并预选（跳审批中心）、标记 Seen、Dismissed、静音 15min、去审批中心；不在此批准/拒绝（R94） | R30/R93/R94/R95、M24、模块 27 |

**矩阵的四条硬约束。**

1. **默认形态不隐藏失败。** `Failed`、`OutcomeUnknown`、`NeedsManualReconciliation`、`Unverified` 必须有独立词与符号，不得折叠成“其他”（R9/R40）。
2. **操作分级。** 只读操作不需要 CAS；改变权威状态的操作必须带 `expected_revision`/`decision_seq`/`idempotency_key`。界面显示“该操作可能与他人冲突”。
3. **来源可回溯。** 每个对象都能显示 `work_uid`、`revision`、`seq/watermark` 与模块编号；R102 要求每个面板可见其来源版本。
4. **按钮即命令。** 每个可操作控件必须在 §8.3 的封闭命令枚举里有唯一映射，并有契约测试；没有命令的控件只能只读展示或标“未接入”，不得可点。

### D3A 契约 §1 其余对象的入口矩阵

D3 的 15 类是默认呈现层，不等于契约 §1 的全部。下表给每个其余对象一个入口或明确的未接入登记；未接入项按 M28 显示“未接入 · 阶段 · 文档链接”，不得给假按钮。状态列使用 S1–S6 阶段（§11.2）。

| 对象（契约 §1） | TUI 入口 | 形态与阶段 |
|---|---|---|
| PlanView / PlanDocument / PlanGraph | 计划卡、`/work plan diff/approve/reject/force-accept` | 面板，S4 |
| ClarificationRequest / ContractApproval / ContractDrift | 问题卡、`/work contract clarify/approve/change` | 面板，S4 |
| ProfilePin / ResolutionReport / ProfileDrift | Work 头 pin、`/work profile why/diff`、重批入口 | 只读+命令，S6 |
| SchedulerView / Occurrence / PauseRequest / AdmissionDecision / RejectReason / DegradeAction | `/work schedule`、Work 头 `scheduling.pause`、`/work run-now/accept/abandon` | 面板，S6 |
| WorkspaceRevision / BindingScope / WriterToken / IsolationTier / NetworkPolicy / EnvironmentIdentity | `/work workspace`、`/work workspace re-probe` | 只读+命令，S5 |
| CompositeRecord / IntegrationOutcome | `/work integration` | 只读，S6 |
| MemoryEntryV2 / TombstoneV2 / DeletionReport | `/work memory` | 面板，S5 |
| RecoveryProposal / DeadLetter | 恢复卡、`/work recovery`、`/work dead-letter` | 面板，S5 |
| EgressVerdict / RuleOfTwo / TrustLabel | 信任与出网面板、审批卡风险段 | 只读+declassify，S6 |
| AuditEvent / AuditQuery / VerifyReport / ReplayPlan | `/work audit query/verify/replay` | CLI+只读，S6 |
| ModelFingerprint / FitDecision | `/work model status` | 只读，S6 |
| ConnectorInstallation / EffectJournalEntry | `/work connector`、kill switch、effect 对账 | 面板，S6；未接入按 M28 登记 |
| PortfolioSnapshot / ReadGap / WorkPortfolioNode | `/work portfolio` | 只读，S5 |
| AttentionRequest / AttentionKind / AskClass | 收件箱与审批卡的内部字段，不单独建对象 | 内嵌，S2 |
| GrantEnvelope / StandingGrant | `/work grants`、审批卡 `A`/`r` | 面板，S3 |
| ApprovalBinding | 审批卡 `v` | 只读，S3 |
| HandoffPacket | handoff 卡、`/work handoff` | 面板，S4 UI；数据依赖 04 读模型，未合入前显式未接入（§11.2 记 blocked，不得 mock） |
| FocusResolution / FocusCandidate | 状态带、`/work focus`、候选选择 | 面板，S2 |
| WorkHeaderV2 身份字段（tenant/owner/visibility/identity_event_seq） | Work 头只读行 | 只读，S1 |
| WorkScopeHeader / ViewerAccess / 转移与 share | 无入口 | 未接入（M19 单主体），S6 登记 |

### D4 中断与注意力分级

**决策。** TUI **不自己判断重要性**，只消费 03/04 给出的 `AttentionRequest`（kind 8 类、ask_class 7 类、blocking、`deadline_at`、`delivery_level`、`on_silence`、`severity`），按确定性规则映射为终端行为：

| DeliveryLevel | 终端行为 | 声音/OSC | 是否进入收件箱 |
|---|---|---|---|
| Passive | 只更新状态带/对象徽标，不改变输入焦点 | 无 | 否（可查询） |
| Inbox | 收件箱条目 + 角标；在断点（一轮结束、Run settle、用户回到终端）汇总 | 无 | 是 |
| Active | 非阻塞覆盖层或内联卡片，`F4` 可暂存；同一时刻最多一个 Active | 失焦时 OSC 9/响铃（若开启） | 是 |
| Immediate | 阻塞覆盖层，输入焦点转到卡片；仍允许 `Esc` 暂存（若 `on_silence` 允许），但状态带持续红色提示 | OSC 9 + 响铃，受 27 策略与静音约束 | 是 |

**规则。**

- `blocking=false` 的进度一律不进 Active/Immediate；Worker 心跳、工具开始/结束只更新聚合计数。
- 进度摘要按 30 秒/5 分钟两级合并，最多 20 条（R95）；同一 `dedup_key` 折叠。
- 同一设备一个时刻只显示一个 Active/Immediate 覆盖层；其余排队，状态带显示 `+2 待处理`。
- 截止时间只来自服务端 `deadline_at`；客户端按本地单调时钟渲染剩余秒数，**不做本地定时决策**，到期以服务端事件为准（M15）。
- 不用 LLM 判断“是否值得打扰”；分级规则带 `rule_id`，可审计、可回归测试。
- **客户端展示节流阈值（本地偏好，不是平台预算）。** Active+Immediate 本地提示上限 ≤6 次/小时/客户端，同一 Work 连续打断间隔 ≥90s；超限只排队到下一窗口，不改变 `DeliveryLevel`、不降级审批/安全/失败类、不落 ledger、不进协议。`blocking` 审批/安全/失败类不受上限约束，但必须写审计且不计入配额；`Immediate` 从不合并。合并、免打扰与静默时段交给 27 的通知合并策略。R95 只覆盖进度合并 30s/5min/上限 20 条，6 次与 90s 是本节自声明（若要成为平台规则，须先在契约补 R95a）。
- **后台完成**：非当前焦点 Work 的 L1 settle 只进 Inbox 摘要（按 27 的 0s/30s/15min 档），不弹 Active；若用户正在另一 Work 输入，OSC 9 也只发一条合并通知，正文含 Work 短 id 与“已完成/失败/部分”。绝不因为“后台跑完了”抢焦点。

**理由。** 终端的打断成本比桌面更高（会抢占输入、破坏 scrollback）。文献支持按断点批处理；产品上用户要的是“该我时才找我”。

**依据。** 03 §4 `AttentionRequest` 与 DeliveryLevel；27 的升级表（审批 0s/60s/180s…）；Horvitz、Mark、Fitz；R37（审批等待不是优先级带）、R95。

**反面证据与应对。** 如果分级规则过于保守，阻塞审批可能被埋在收件箱。应对：`blocking=true` 且 `ask_class=approval` 永远至少 Active；Immediate 只用于 `on_silence` 会造成不可逆后果或安全阈值。规则变更必须走配置与快照测试。

**被否决的备选。** ① 按消息类型写死声音：与 27 策略冲突。② 终端焦点决定是否提醒：tmux/SSH 不可靠（见 opencode 的 `focus=unknown`）。③ 所有事件都进时间线：噪音淹没回执与决策。

### D5 焦点、多端与 focus lease

**决策。**

1. **单一焦点。** 任意时刻只有一个 Work 处于 focus（03）；变更只能由显式命令触发：`/work use <id>` 或 `alt+1..9`。数字键只在 `FocusResolution::Required`（存在候选）时生效，选择 `candidates` 前 9 项；其他时候提示“当前无候选，请用 /work use”。V1 不做自然语言自动切换。
2. **本端视图固定是本地状态。** `view_pin` 按 03 D8 只记三件：哪个面板在前台、滚动位置、折叠/展开状态；不参与调度、不影响别端、不写 Work 账本，也不等于 focus。
3. **focus lease 单写者。** 四种租约互不相同：focus lease（10min/60s，本模块 D5 声明，字段由 03 D8 定义）、02 D6 的 Work claim（`ClaimOwner{work_uid, expected_epoch, lease_ms}`）、R25 交付物 claim（10min/60s）、04 D10 的 attention claim（60s/20s）。TUI 发 `focus.use {work_uid, expected_focus_epoch}`，owner 取自连接注册，不在 body 传 `client_id`；成功才切换。冲突是命令响应 `E_CONFLICT{current}`（不是视图状态），界面显示“焦点在另一设备（desktop-1），当前只读”，提供显式“接管”。
4. **Desktop 同时在线时**：TUI 仍可读全部对象、可查看审批；改变焦点、提交用户指令、接受未验证等写操作需持有 lease。审批决策不要求焦点，但要求 `decision_seq` CAS（D6）。
5. **断连与租约。** lease 由服务端按 10min 有效期 / 60s 心跳回收；TUI 掉线后不本地补发，重连先拉快照并按 `watermark_seq` 判断 gap。R99 的序号语义由服务端执行，TUI 只显示 revoke 原因与当前 owner。
6. **深链只预选。** 通知或桌面传来的深链只填 `preselect_work_uid`，必须用户确认才切换（M11/R94）。

**理由。** 多端最常见的事故是两端同时“以为自己是焦点”，各自提交指令或验收。单写者 + 显式接管 + CAS 能把冲突变成可见的分支，而不是静默覆盖。

**依据。** 03 focus 与 `ForegroundSnapshot`；R12（迟到结果只作历史）、R21/R43、M11；24 的 client 注册与 per-request 身份；28 的 portfolio pin 与 focus 分离。

**反面证据与应对。** 单写者会让“在 TUI 随手继续”多一步确认。应对：同一 `client_id` 的短期重连自动恢复 lease；只在检测到另一活跃设备时要求接管。若用户频繁双端切换，提供“默认本端优先”的本地偏好，但服务端仍以 epoch 裁决。

**被否决的备选。** ① 两端都可写、最后写入者获胜：会覆盖验收与审批。② focus 跟随最近活动自动切换：违背模块 03 D6，且会打断用户。③ 用桌面端作为唯一焦点源：SSH/无桌面场景不可用。

### D6 审批卡与审批中心

**决策。** 审批只有一个入口形态：`ApprovalRequest` 卡片；审批中心（`F5`）是队列视图，不复制决策逻辑。

**卡片必填字段（按 80 列可读排序）。**

1. 动作与目标：`写文件 crates/billing/src/settle.rs（覆盖 42 行）`。
2. 可逆性与爆炸半径：能否回滚、影响仓库/网络/外部系统、是否不可逆（R98）。
3. 风险与 PM 理由：`风险中 · PM：迁移收尾，需改结算入口`。
4. 剩余时间：服务端 `deadline_at` 计算的 `剩余 04:12`；TTL 默认 10 分钟、可配 1–60 分钟（模块 19 D7）。
5. 绑定摘要：`policy p-7 rev 12 · grant g-2 (once) · executor exec-1`；`v` 展开 16 字段（R77）。
6. SecretUse（如有）：只显示用途、范围与到期，不显示密文；R78/R61 只允许占位符。
7. 操作：`[a] 允许一次`、`[A] 本 Work 内允许`、`[d] 拒绝`、`[v] 查看完整绑定`、`[e] 改参`、`[w] 等待`、`[R] 重启`（仅 Failed/OutcomeUnknown）、`[f] FullAccess`（强确认、不默认）。`A` 必须二次确认并生成 StandingGrant（同 principal、TTL 上限）；改参即重新校验 binding、原审批失效；暂停 Work 不在审批 decision 内，入口在 Work 头的调度徽标。
8. 状态脚注：`决策在此处生效；其他端已决策时显示冲突，不覆盖`。

**TTL 与 CAS。**

- 卡片只渲染倒计时，不自行判定过期；服务端到期发 `Expired` 事件，卡片保留并显示“已过期（未批准）”，不静默消失。
- 50%/80% 提醒由服务端/27 触发；TUI 只负责显示。**永不自动批准**；`on_silence` 为 `declined` 时，超时显示“按策略视为拒绝”，并给审计行。
- 每个决策带 `decision_seq`；服务端 CAS 失败返回 `E_CONFLICT{current}`，界面显示“desktop-1 已在 09:33 允许”，本端按钮变为只读，不能覆盖。
- 状态机按 19 D6：`Pending → ApprovedPendingExecution → Executing → Executed/Failed/OutcomeUnknown`，或 `Denied/Expired/Invalidated`。`ApprovedPendingExecution` 文案固定为“已批准，等待执行”；`OutcomeUnknown` 必须给“去核对”入口，不得写“失败”。
- 批量操作只允许批量拒绝；批量允许被禁止（误批风险）。

**问题卡（QuestionCard）。** 与审批卡分开渲染，即使外观相似也不共用状态机。规则：1–3 个问题、每题 2–4 个选项、必须有 `default_action`（R20）；选项用数字键选择，`l` 表示稍后（若 `on_silence` 允许），`Esc` 只收起不回答。回答按 `ClarificationRequest` 结构化提交（`contract.clarify`；注意力来源用 `kiana.attention.response`），聊天区只回显答案，不把回答当自由文本消息，也不产生审批记录；问题卡不阻塞工具执行，除非 `blocking=true`。若问题与审批同时到达，审批优先显示，问题排队。

**授权与信任面。** `/work grants` 按来源分组显示 GrantEnvelope（StandingGrant/WorkGrant/CapabilityGrant），同一 principal 可撤销；审批卡 `r` 直接撤销对应 grant。信任/出网面只读展示 TrustLabel、RenderedSection nonce、EgressVerdict Allow/Deny/Ask、RuleOfTwo 降级提示；`declassify` 与 `view raw` 需显式确认并写审计，查看 raw 不执行其中内容。每个动作映射到契约 §2.6 的 approval decision/remember/revoke/FullAccess/edit args/wait/restart/subagent proof/auto-review/violation 与 egress approve/declassify/view raw。

**审批中心。** 排序键 `(deadline_at, severity)`；显示来源 Work、动作摘要、状态、是否阻塞。已决策项保留一段时间供审计，不可再次决策。通知与深链只能跳转到中心并预选，不能在通知里直接批准（R94）。

**理由。** 误批比误拒代价高；终端更容易误触，因此默认动作是拒绝；暂停属于调度控制，不是审批动作，不能混进 decision 枚举。TTL 与 CAS 让“慢一步”和“两端同时点”都有确定结果。

**依据。** R76/R77/R78/R94；19 D6/D7；25 的信任与出网；Goose 的 `staleApprovalRequest` 文案；Codex 的全屏审批；`audit-work.md` 对 TTL 600000 与 `on_silence` 的替换要求。

**反面证据与应对。** 字段过多会让卡片在 80 列下不可读。应对：默认只显示 6 组摘要，完整绑定必须能全屏查看；若终端宽度不足且用户按 `a`，先强制打开 `v` 视图，确认后再允许。审批中心不显示完整命令，避免肩窥。

**被否决的备选。** ① 通知里直接批准：R94 禁止。② 超时自动拒绝且不通知：用户不知道 Work 被卡住。③ 允许 `Enter` 作为“允许”：误触风险高；`Enter` 只用于打开详情。

### D7 空态、错误、断连与恢复

**决策。** 五类空态分开表达，不允许一个“暂无数据”糊过去：

| 空态 | 文案与后续动作 |
|---|---|
| 没有 Work | `还没有 Work。输入目标开始，或 /work create <目标>`；展示当前会话最近 3 个候选（若有） |
| 未启用 | `Work 功能未启用`；给出启用命令/配置路径；不显示空列表 |
| 无权限 | `当前主体无权查看此 Work`；显示审计 id；不提供主体切换入口（v1 单机单安装主体，跨设备/多主体标“未启用”，M19） |
| 离线 | `与后台失去同步，显示的是 watermark_seq=1234 的快照`；给重连状态与最后更新时间（跨进程模式适用） |
| 过滤为空 | `没有匹配“待我处理”的条目`；给清除过滤的快捷键 |

**错误对象。** 统一用结构化错误（唯一 schema：WP21 v2 §6.12，模块 31 须同此）：`state`、`reason`、`message_key`、`message_args`、`doc_url`、`trace_id`、`retry_after_ms`、`suggested_action`；`state ∈ empty|error|offline|expired|conflict`，`reason` 是稳定代码，`message_args` 只放原始值，可选字段缺失不得推断成功。UI 本地类型可映射 camelCase，协议与 fixture 只认 snake_case。终端显示“一句话 + 建议动作 + trace_id”，原始错误只进 `v` 详情；不得只显示 `error: ...`。

**断连。**

1. **仅跨进程模式。** 进程内 TUI 与 `AgentSession` 同 LocalSet，不存在 daemon 断连；以下规则用于后续接入共享会话主机的跨进程客户端。断开时顶部横幅：`与后台会话断开 · 最后 watermark_seq 1234 · 界面可能过期 · 正在重连（3s）`；输入框仍可编辑但不提交（或提交进入明确的 outbox 前先禁用，V1 选择禁用，避免重放）。
2. 重连先拉 `ForegroundSnapshot`，比较 `watermark_seq`；若服务端 `server.restarted` 或水位回退，清空本地派生状态并提示“服务重启，已重建视图”。
3. 有 gap 时请求全量快照，不拼接 delta；快照期间显示骨架屏，不用旧数据假装实时（R99）。
4. 断连期间到达的通知在重连后按 `seq` 顺序补显，但已过期的审批显示“已过期”，不再给批准按钮。

**恢复。** `NeedsManualReconciliation` 必须出现在收件箱与 Work 头部；按 M9 把 Work、验收、连接器三个命名空间分开显示（各自徽标、入口、动作），不得用一个“人工对账”按钮。恢复卡按 R82/§2.6 展示 RecoveryFacts、触发原因与 9 个动作：`Resume`、`RetryStep`、`MarkExecuted`、`MarkNotExecutedAndRetry`、`Abandon`、`RestoreWorkspace`、`ReviewLateResult`、`Defer`、`Escalate`；`apply` 与 `MarkExecuted` 互斥，过期提案拒绝；`RestoreWorkspace`/`ReplayUserPrompt` 需强确认且不改历史；DeadLetter 列表可查看与 `ClearDeadLetter` 清理，所有动作写审计。R82 禁止自动重放；R12 迟到结果只作为历史，不改变已验收结论，除非重新走验收。

**理由。** 终端用户最容易在断连时误以为“任务还在正常跑”。必须让“我看到的可能过期”成为显式事实；恢复动作要可审计。

**依据。** audit-protocol §3 的空态/错误/重连要求；OpenHands 的连接宽限思想（审计转引）；R40/R82/R99；R9“永不隐藏失败/未知/部分”。

**反面证据与应对。** 频繁横幅会打扰。应对：短暂抖动（<2s）只在状态行显示小图标；超过阈值才升为横幅；恢复后自动消失并保留一条历史行。

**被否决的备选。** ① 静默重试、界面不动：用户会基于过期数据做决策。② 断连即退出：丢失输入与浏览位置。③ 本地排队写操作：重连后重放会与 CAS 冲突且可能重复副作用。

### D8 无障碍与国际化

**决策。**

- **两种渲染模式**：默认视觉模式；无障碍模式通过环境变量 `KIANA_A11Y=1`、配置项或自动探测启用。无障碍模式强制：不使用 alt screen、不做局部刷屏、使用线性追加输出、静态文本替代 spinner、状态词替代颜色、每个语义块有明确标题。
- **语义块顺序固定**：`Work 头 → 需要你的事 → 最近决策 → 回执 → 验收 → 其他`。屏幕阅读器读到的顺序与视觉顺序一致，不依赖光标位置。
- **颜色不是唯一编码**：每个状态同时有词与符号（如 `! 阻塞`、`? 待确认`、`× 失败`、`~ 未知`）。主题必须提供无色/高对比/色盲友好三套；WCAG 2.2 的 1.4.1、1.4.10、4.1.3 作为检查项（规范条款未逐字核对，置信高）。
- **动态公告**：新增 Active/Immediate 事项时输出一行可朗读的完整句子（`新审批：写文件 settle.rs，剩余 4 分 12 秒，按 a 允许，d 拒绝`）；进度更新不逐条朗读，只在摘要时朗读。
- **i18n**：所有 UI 文案走 catalog（键 + 参数），禁止在渲染路径硬编码中文；当前 `interactive_mode/events.rs` 中有硬编码中文（audit-tui I-1），S6 必须外置。locale 协商顺序：显式 `--lang` > 配置 > `LC_ALL/LC_MESSAGES` > 默认；用户内容、Work 标题、证据原文不翻译。
- **双向文本与宽字符**：所有外部文本先经统一 sanitizer（去 ANSI/OSC/DCS/CSI、控制字符、bidi 覆盖），再按显示宽度截断；CJK/emoji 按 2 列计算，截断不劈开组合字符。

**理由。** 终端无障碍不是“加个 `--no-color`”；盲用户需要线性、可复读、无动画的语义流。i18n 若不在渲染层收口，后续每加一个面板都会漏。

**依据。** audit-tui A-1..A-9、I-1..I-7；Gemini 的 ScreenReaderAppLayout 与 no-color 主题；Codex 的 screen_reader 探测；WCAG 2.2 条款。

**反面证据与应对。** 线性模式信息密度低，熟练用户会觉得慢。应对：无障碍模式可单独开关，不与“窄终端模式”绑定；提供“仅关键事件朗读”的二级选项。

**被否决的备选。** ① 只支持 `NO_COLOR`：不解决顺序与动态公告。② 自动探测失败就默认无障碍：会让普通用户困惑；探测失败应回退视觉模式并提示可手动开启。

### D9 性能预算与 scrollback

**决策。**

- **首屏**：本地 attach 到可交互 ≤150ms（热路径），daemon 冷启动后首屏 ≤1.5s；首屏先渲染状态带与最近 20 条，快照其余部分后台补齐，不用空白等待。
- **增量渲染**：复用现有宿主驱动循环（`tui_renderer.rs` 的 10ms pump、`tui.rs:4271` 的 `MIN_RENDER_INTERVAL_MS=16`）与 `main_screen.rs:1368` 的行级 diff；Work 事件按 33ms 窗口合并，单帧只应用一次。禁止每个 delta 触发整屏重绘。
- **预算**：120×40 下 p95 帧耗时 ≤16ms；200×50 下 ≤40ms；空闲 CPU ≤5%；常驻内存增量 ≤30MB（不含证据正文）。超过预算时降级为“只在断点刷新”，状态带提示。
- **长列表**：收件箱/Work 列表/证据行采用窗口化，只渲染可见行 + 上下各 5 行缓冲；单页最多 200 行，超出分页。工作台 board 与列表按握手 `limits` 分页：默认 20 项、单次响应 ≤16KB，超出用 cursor；阈值来自 limits，不引用 R26。
- **scrollback 政策**：只有回执提交、验收结论、生命周期变化、用户显式展开证据四类内容允许写入主屏 scrollback；流式 token、进度、心跳只在内联活动区。写入前计算显示宽度并保留原始纯文本副本，保证复制不丢格式。
- **证据展开**：默认只读 4KiB 摘要；展开一层最多 64KiB；原文分页 32KiB（R67）。大 diff 只在工作台中按需读取，读完即释放，不常驻。
- **复制模式**：内联模式优先使用终端原生选择与复制；工作台提供 `y`（复制对象 content-addressed 定位）与 `/work copy <object>`（纯文本导出）。不实现自定义鼠标选择；OSC 52 默认关闭，只有用户显式开启时才写入系统剪贴板。alt screen 退出后，终端原生选择仍可回读内联 scrollback。
- **resize**：只重排 Kiana 拥有的活动区；已提交 scrollback 不重写，宽度变化后旧行可能错位，状态带提示“历史行不重排”。退出 alt screen 时按当前宽度重绘活动区。

**理由。** 终端没有虚拟 DOM，整屏重绘会闪、会破坏阅读位置；证据正文是内存与 token 的大头，必须按需。

**依据。** `code-tui-host.md` 的渲染事实；Codex `transcript_reflow.rs` 的 resize 代价说明；R67；audit-tui N-7。

**反面证据与应对。** 分页会增加操作次数。应对：常用对象（回执摘要、未完成义务）不分页；只在证据原文与大列表分页，并保留“继续读”单键。

**被否决的备选。** ① 所有事件都写 scrollback：不可复制、不可重排、噪音大。② 用全屏重绘换实现简单：闪屏且耗电。③ 一次性加载全部证据：内存与 IPC 峰值不可控。

### D10 渲染安全与终端通知

**决策。**

- **统一 sanitizer**：TUI 与 Desktop 共用同一实现，处理 ANSI/OSC/DCS/CSI 序列、C0/C1 控制字符、bidi 覆盖与零宽字符；所有来自模型、工具、文件、Work 标题、用户输入的文本在进入渲染前清洗。禁止把原始字节直接写入终端。
- **通知内容用固定模板 + 字段**：标题只含 `Kiana`、Work 短 id、动作类别；正文只含对象类型、目标摘要（清洗后）、剩余时间。绝不把工具输出或用户文本原样作为通知标题；URL 去 userinfo、密钥/令牌/邮箱/手机号按 27 的规则脱敏。
- **OSC 策略**：OSC 9 文本通知沿用现有实现（`crates/kiana-tui/src/terminal.rs:347`，`\x1b]9;{title}: {body}\x07`），仅在终端支持且用户未关闭时发送；OSC 777 默认关闭，需显式开启；OSC 52 剪贴板默认关闭。tmux 下默认不 passthrough，除非检测到用户配置允许；SSH 下只保证响铃与状态行。
- **程序状态 OSC 7501**：现有实现只支持根记录 `state[:app][:kind][:msg]`（`crates/kiana-tui/src/program_status.rs:1-45`，msg 截断 2048 UTF-8 字节），**只映射 L1 Run 状态**，不编码 Work 层级、不写审批/验收内容。不要扩展成层级协议。
- **失败不阻塞**：通知/OSC/响铃失败只记调试日志，不影响 Work、不重试成风暴（R93）。通知的 Seen/Dismissed 是投递事实，不是对象行状态（R93）。
- **不泄露**：非前台 Work 的标题在通知中默认脱敏为 `Work w-8f3a`；`ProjectionLevel::Public` 时才显示标题（27）。审批卡不显示 Secret 值，只显示用途与句柄。
- **测试**：sanitizer 用属性测试（任意字节序列不产生可执行控制序列）；OSC 序列用快照断言完整字节；tmux/SSH 能力用伪终端矩阵测试。

**理由。** 终端转义注入能把“显示一条证据”变成执行剪贴板写入或伪造界面；通知是最容易泄露上下文的地方。Kiana 的终端输出必须默认可信。

**依据。** audit-tui I-4（bidi/ANSI）、M-4/M-5（投影与脱敏）、R30/R61/R93/R94；27 的通知字段与脱敏规则；M20 把 sanitizer 标为未核实但要求统一实现。

**反面证据与应对。** 过度脱敏会让通知失去可操作性。应对：通知只承担“指向”，点击/切换后在工作台看完整信息；重要审批用 Immediate 卡片而不是系统通知。

**被否决的备选。** ① 直接透传 ANSI：不可信。② 关闭所有 OSC：会失去终端原生通知能力，且用户明确要求后台完成提醒。③ 扩展 OSC 7501 为 Work 协议：终端兼容性差，且现有实现只解析根记录。

### D11 能力探测、窄终端与远程会话

**决策。**

- **断点**：`≥120×40` 完整工作台（三区）；`80–119 列` 两区（会话 + 可折叠右栏）；`60–79 列` 单列 + 一行状态带；`40–59 列` 或 `15–23 行` 最小模式（只显示会话、状态带、收件箱计数）；`<40 列` 或 `<15 行` 纯文本模式（无边框、无颜色、逐行输出）。任何断点都要能读、能审批、能退出。
- **终端能力降级可见**：按本模块定义的 `终端能力 L0–L6` 显示本端失去了什么（图片、鼠标、颜色、OSC、富 diff、多栏、动画）；这是渲染能力分级，不是 R48 的预算降级。用户可手动锁定更低级别以稳定输出。
- **能力探测**：宽度/高度、颜色深度、Unicode 版本、图片协议、超链接、焦点事件、剪贴板、tmux/screen、SSH、mosh。探测来自环境变量与终端查询，均带超时与手动覆盖（参考现有 `terminal_image.rs` 的 `KIANA_HYPERLINKS`/`KIANA_IMAGE_PROTOCOL`/`KIANA_TRUE_COLOR` 覆盖点）。探测失败按最保守能力运行，不阻塞启动。
- **SSH/tmux**：默认关闭图片与 OSC 52；焦点事件不可信（`?1004h` 可能被转发或丢弃），因此不以焦点决定通知；tmux 的窗口尺寸变化可能滞后，resize 后 200ms 内不基于宽度做不可逆布局决定；mosh 断线重连按重连处理（D7），不重放命令。
- **键盘可达**：所有操作有键位；不依赖鼠标；不假设 `Alt` 可用（macOS Terminal/SSH 可能吞掉），每个 `Alt` 快捷键都有斜杠命令等价路径。
- **最小可用承诺**：40×15 下仍必须能：看见当前 Work 与四层状态、打开收件箱、完成一次审批/拒绝、退出 Workbench。若做不到，进入纯文本模式并打印等价命令。

**理由。** Work 可能跑在远程服务器、容器、tmux 或手机 SSH 客户端上；如果工作台只在 120 列好看，等于把 Work 锁在桌面。

**依据。** audit-tui N-1..N-8、K-1..K-10；Codex 的窄屏标签策略；Gemini 的 90% 宽度线性布局；R43；本模块 D11 的终端能力分级。

**反面证据与应对。** 最小模式信息不足，可能诱发误批。应对：最小模式下审批强制进入逐字段确认；不显示“允许/拒绝”的快捷单键，必须输入 `allow`/`deny` 并确认，避免狭窄界面误触。

**被否决的备选。** ① 低于 80 列直接拒绝启动：SSH 场景不可用。② 自动缩小字体/布局（终端做不到）。③ 只支持 tmux 内使用：排除普通终端。

### D12 协议与数据边界

**决策。**

1. **只消费协议，不猜状态。** TUI 的输入是 `ForegroundSnapshot` 与 `ForegroundDelta`（03）、`notify.*`（27）与结构化命令回执；不直接读 Work 存储、不自行聚合账本。
2. **命令形状统一**：事件帧用 15 字段 envelope（`schema_version/kind/type/work_uid/contract_hash/revision/owner_epoch/seq/watermark/origin/ids/invalidates/evidence_refs/payload/trace_id`）；`command/result/error` 帧用各自形状（`{v,schema_version,kind:"command",id,method,params}` / `{v,schema_version,kind:"result",id,result}` / `{v,schema_version,kind:"error",id,error}`），不套事件 envelope。所有写命令必须有幂等键；重试返回同一结果，不重复副作用。`origin` 只由服务端填写（`srv` 或 `client:<id>`），客户端提交一律忽略；body 不传 `client_id`；`focus.use {work_uid, expected_focus_epoch}`；审批 `approval.decide {approval_id, decision_seq, decision: allow_once|allow_always|deny, scope: session|local|project, reason?}`；收件箱 `inbox.read`/`inbox.ack`；通知 `notify.ack {id, fact: seen|dismissed|acted}`。
3. **JSON 走 `kiana-json`**：数字格式、键序、转义与现有事件流一致（`event_feed.rs:356` 为 `publish`，`stringify` 在 `:374` 与 `:433`）；新增协议消息必须带 `schema_version`，未知 kind 忽略并显示“本端不支持该事件”，不崩溃、不误判。
4. **版本与水位**：每个快照带 `watermark_seq`；delta 带 `from_seq/to_seq` 与 `events`，只含事件、不含状态字段清单。客户端只接受连续序列：`from_seq != last_seq`、超过 `limits.event_retention` 或单帧 `max_line_bytes` 时重取全量快照。所有面板显示来源 `revision/seq`（R102）。
5. **本地持久化最小化**：只存 UI 偏好（布局、主题、无障碍开关、`view_pin`、最近 Work 短 id）；不存 unread 计数、不存审批状态、不存 Work 账本副本（M23）。清除本地状态不影响权威状态。
6. **多客户端**：每个 TUI 实例在连接注册时获得 `client_id`（24），身份只从握手/连接元数据取，不放入命令 body；服务端审计可区分来源。无凭据时回退只读，不允许写。
7. **时间**：服务端 `server_time_ms` 与本地时钟偏差只用于显示；截止、TTL、重试全部以服务端为准。

**理由。** 终端是最容易“本地补一个状态”的地方，一旦补了就会出现两端不一致和不可审计的决策。协议化还能让 Desktop 复用同一套语义。

**依据。** 03 §4；WP21 的 envelope/limits/resync；R8/R99/R102；24 的 client 模型；M21/M23/M25。

**反面证据与应对。** 严格协议会让早期功能落地慢。应对：S1 先做只读快照，S2 再加命令；用契约测试与录制回放保证不偏离。允许 `unknown` 事件被安全忽略，避免服务端先行升级导致终端崩溃。

**被否决的备选。** ① TUI 直接读 SQLite/账本文件：绕过权限与审计。② 本地维护 unread：与 03 收件箱冲突。③ 自定义第二套 JSON 序列化：破坏字节稳定与跨端一致。

## 6 线框

以下线框按等宽字体绘制，CJK 按双宽计算；宽度标注为终端列数，高度省略空白行。所有线框中的文案都受 D8 的 i18n 与 D10 的 sanitizer 约束。

### 6.1 120×40 标准工作台（F2，alt screen）

```text
┌ Kiana · Workbench 120×40 ──────────────────────────────────────────────────────────────────────────────────────────┐
│ WORK  w-8f3a  迁移计费结算到 v2        RUNNING  ·  L2 回执 Partial  ·  L3 验收 Unverified  ·  待你 1               │
│ PM 主线 3/7 节点  ·  Worker 2/3  ·  Sub-PM 0/1  ·  预算 62%  ·  事实 41 / 待复核 2  ·  收件箱 3                    │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ 工作 (4)               会话 / 时间线                                          义务与证据                           │
│ ● w-8f3a 计费 v2       你  09:12  把退款路径也纳入，别改对外 API                待你: 审批 1  问题 0               │
│ ○ w-71c2 文档站        PM  09:13  决策 D-14  先迁移结算，再退款；理由…           阻塞: 1                           │
│ ○ w-55de 数据修复      09:20  Worker W1  完成 3/5 文件 · 证据 e-91f2              预算 62% ██████░░░░              │
│ + 新建                 09:24  PM  复核回执: Partial，缺回归证据 → 追加 W2          Compile 12.4k tok               │
│                        09:31  Worker W2  运行中 … 5 分钟无输出（不是失败）       证据 e-91f2 [展开]                │
│ 收件箱 3                                                                        事实 f-3 待复核 [看]               │
│ ! 审批 a-77  剩余 4:12  10:02  PM  等待 W2 回执；未提交验收                        Sub-PM: 无                      │
│ ? 问题 q-12  剩余 无      ── 输入（Enter 发送 / Ctrl+J 换行）──────────────────                                    │
│ ✓ 回执 rc-30  Partial   > _                                                                                        │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ F2 工作台   F4 收件箱   F5 审批   F6 证据   F7 预算   F8 事实   F9 Sub-PM   ? 帮助   Esc 关闭覆盖层                │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

读法：顶两行是全局状态带（L4 生命周期、L2 回执、L3 验收、待你事项）；左栏是 Work 候选与收件箱；中栏是唯一的会话流；右栏只放“义务、预算、证据、事实”四个入口。任何卡片都不得跨栏覆盖输入框。

### 6.2 80×24 窄屏（两区折叠）

```text
┌ Kiana Work · 80×24 ────────────────────────────────────────────────────────┐
│ w-8f3a 计费 v2 · RUNNING · 预算 62% · 待你 1 · 箱 3                        │
│ L2 回执 Partial · L3 验收 Unverified                                       │
├────────────────────────────────────────────────────────────────────────────┤
│ 你  09:12  把退款路径也纳入，别改对外 API                                  │
│ PM  09:13  决策 D-14 先迁移结算再退款（理由: …）                           │
│ W1  09:20  完成 3/5 文件 · 证据 e-91f2                                     │
│ PM  09:24  回执 Partial，缺回归证据 → 追加 W2                              │
│ W2  09:31  运行中（5 分钟无输出，不是失败）                                │
│ PM  10:02  等待 W2 回执；未提交验收                                        │
│                                                                            │
│ ── 需要你 ──────────────────────────────────────────────                   │
│ ! a-77 审批 写 billing/settle.rs  剩余 4:12  [a]允许 [d]拒绝 [v]绑定       │
│ ? q-12 问题 验收标准 2 与 3 冲突     [1][2][3] 回答 [l]稍后                │
├────────────────────────────────────────────────────────────────────────────┤
│ ── 输入 ────────────────────────────────────────────────                   │
│ > _                                                                        │
├────────────────────────────────────────────────────────────────────────────┤
│ F2 工作台  F4 收件箱(3)  F5 审批(1)  ? 帮助  Esc 关闭                      │
└────────────────────────────────────────────────────────────────────────────┘
```

80 列下左栏折叠为 `F2` 内的列表；会话与“需要你”始终同屏；审批可 `v` 全屏。

### 6.3 60×20 最小模式

```text
┌ Kiana 60×20 最小模式 ────────────────────────────────────┐
│ w-8f3a 计费 v2                                           │
│ RUNNING · L2 Partial · L3 Unverified                     │
│ 预算62% · 待你1 · 箱3                                    │
├──────────────────────────────────────────────────────────┤
│ [1] 会话                                                 │
│ 你 退款路径也纳入，别改 API                              │
│ PM 决策 D-14 先结算后退款                                │
│ W1 3/5 文件 · e-91f2                                     │
│ PM 回执 Partial → W2                                     │
│ W2 运行中（无输出≠失败）                                 │
│                                                          │
│ > _                                                      │
├──────────────────────────────────────────────────────────┤
│ 1会话 2工作 3箱 4审批 5证据 ?帮助                        │
└──────────────────────────────────────────────────────────┘
```

60 列下用数字键切换五个页面；`2 工作` 页面用上下键选择 Work，`4 审批` 页面逐字段确认，不允许单键允许（D11）。

### 6.4 收件箱与 ReturnView（F4）

```text
┌ 收件箱 + ReturnView（F4，120×40） ─────────────────────────────────────────────────────────────────────────────────┐
│ 收件箱 · 3 项 · 本地稳定排序: read, kind, created（InboxItem）                                                      │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ ! a-77  审批  写 src/billing/*.rs      剩余 4:12   阻塞    w-8f3a   [a]允许 [d]拒绝 [v]绑定                        │
│ ? q-12  问题  验收标准 2 与 3 冲突      剩余 无      阻塞    w-8f3a   [1][2][3] 回答 [l]稍后                       │
│ ✓ rc-30 回执  W3 文档站修复完成         Partial      非阻塞  w-71c2   [r]看回执 [o]看证据                          │
│ · m-5   记忆候选 项目约定：结算测试用 nextest  非阻塞 w-8f3a  [y]接受 [n]拒绝 [e]编辑                              │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ ReturnView（回到终端时）                                                                                           │
│ 回执 rc-30 Partial · 未完成义务 2 · 环境差异 workspace rev 41→43 · 未决事实 f-3 v4                                 │
│ 续跑  w-71c2 文档站      [Enter] 续跑   [o] 查看全部   [i] 忽略（本地，不上行）                                    │
│ 候选预览（FocusCandidate，点击只预览）: w-55de 数据修复 · w-8f3a 计费 v2                                           │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

收件箱按 03 `InboxItem` 字段本地稳定排序（`read, kind, created`），不引用 ReturnView 规则。`ReturnView` 是“回来时恢复上下文”的四段视图：回执（`receipt_id`）、未完成义务、环境差异（EnvironmentIdentity/workspace revision）、未决事实（FactVersion/UnknownReason），断言零 model/token；候选 Work 只作 `FocusCandidate` 预览，点击只预览、不切换。`Esc` 只关闭面板，不改变焦点。

### 6.5 审批卡（覆盖层）

```text
┌ 审批卡 a-77（覆盖层，120×40） ─────────────────────────────────────────────────────────────────────────────────────┐
│ 审批 a-77 · 写文件 · 剩余 04:12                                                                                    │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Work w-8f3a 计费 v2  ·  Run r-21  ·  Tool call tc-9  ·  发起 09:31                                                 │
│ 请求: 写入 crates/billing/src/settle.rs（覆盖 42 行）                                                              │
│ 可逆性: 可回滚（snapshot snap-3） · 影响: 本地仓库 · 网络: 无                                                      │
│ 绑定: policy p-7 rev 12 · grant g-2 (once) · executor exec-1 · 过期 10:00                                          │
│ 预览: - old_settle()  + new_settle()          [v] 展开完整 diff / 绑定 16 字段                                     │
│ 风险: 中  ·  PM 理由: 迁移收尾，需改结算入口                                                                       │
│ SecretUse: 无                                                                                                      │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ [a] 允许一次    [A] 本 Work 内允许（二次确认）    [d] 拒绝    [e] 改参    [w] 等待            │
│ 决策只在此处生效；其他端已决策时显示冲突，不覆盖。                                                                 │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 6.6 回执与证据展开

```text
┌ 回执 rc-31 + 证据展开（120×40） ───────────────────────────────────────────────────────────────────────────────────┐
│ Receipt rc-31 · W2 · Partial（回执不是验收）                                                                       │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ 结论: 结算入口已迁移，退款路径未覆盖；回归仅 3/5 通过                                                              │
│ 变更: 4 文件 +212 −87 · 工作树提交 3f2a1c（未推送）                                                                │
│ 证据: [e-91f2] 测试日志 12.4KB   [e-91f3] diff   [e-91f4] 命令记录                                                 │
│ 未知: 退款路径的幂等性未验证（Unverified）                                                                         │
│ 适用版本: graph_rev 7 · hash 9c1e · fact f-3 rev 4                                                                 │
│ ▼ e-91f2（已展开 · 读取第 1/3 层）                                                                                 │
│    12:01 cargo nextest -p billing ... 3 passed; 2 failed                                                           │
│    failed: refund_is_idempotent, refund_rolls_back                                                                 │
│    来源: content-addressed sha256:91f2… · 采集 09:22 · 只读                                                        │
├────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ 操作: [o] 打开证据  [c] 复制定位  [r] 请求重验  [x] 标记不可用（需理由）                                           │
│ 验收: Verdict Unverified · Gate StaySubmitted · 不显示“完成”                                                       │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

证据展开显示“读取第几层”，因为 R67 限制每次读取 4KiB/64KiB/32KiB；用户必须知道当前看到的是摘要还是原文。`Partial` 的行内不出现“完成”二字，验收行也不出现。

## 7 键位与命令

### 7.1 `/work` 子命令（终端完整集）

现状：`/work` 在 `crates/kiana-session/src/panel_commands.rs:81-111` 中登记为 `tui: false`；TUI 只有 `interactive_mode/commands/panels.rs` 的**一次性文本桥接**（特判 `/work` → `execute_headless`），没有常驻 Workbench 面板或前台订阅。下表“TUI”列是本模块要求新增/改造后的形态；“改造”表示保留现有语义但改变入口或提示。

| 命令 | 现有/新增 | TUI | 语义与约束 |
|---|---|---|---|
| `/work list [--all]` | 现有 | 提供 | 列出当前 principal 可见 Work；默认 20 项、cursor 分页，阈值读 `limits` |
| `/work create <objective> [--accept <criterion>]` | 现有 | 提供 | 创建 Work；返回 `work_uid`；不自动开始执行 |
| `/work use <id>` | 现有 | 改造 | **唯一**显式切换焦点的命令；带 `expected_focus_epoch`，冲突显示“另一设备持有焦点” |
| `/work status [id]` | 现有 | 提供 | 四层状态 + 义务 + 预算 + 最近回执；默认当前 Work |
| `/work runs [id]` | 现有 | 提供 | Run 列表（L1 终态）；不展示 Worker 内部 token |
| `/work submit <id>` | 现有 | 提供 | 提交验收，由 gate 产生 Verdict；要求至少一条 Receipt，显示 Gate 将检查的字段 |
| `/work verify <id>` | 现有 | 改造 | 请求重验/prove；不允许跳过缺失证据；无“裸 finish”路径（M18） |
| `/work accept <id>` | 现有 | **不提供** | 现有实现直接翻转生命周期（见 §11 G7），TUI 不暴露裸接受 |
| `/work reject <id> --reason <r>` | 现有 | **删除** | 违反 R2/R73 的裸 finish 旁路；用户否决走 `rework` 或显式 UserOverride + 审计，写 `Rejected` 只能由 gate |
| `/work rework <id> --reason <r>` | 新增 | 提供 | 请求返工/发起变更（07 review 的 RequestChange）；不直接改生命周期 |
| `/work acceptance close/reconcile <id>` | 新增 | 提供 | 关闭/人工对账；`NeedsManualReconciliation` 需确认并写审计 |
| `/work close <id> [--reason]` | 现有 | 提供 | 关闭已接受/已拒绝/用户接受未验证的 Work；未验收关闭需二次确认 |
| `/work fork <id>` | 现有 | 提供 | 从当前 Work 派生新 Work；显示继承的约束与证据版本 |
| `/work plan diff/approve/reject/force-accept <id>` | 新增 | 提供 | 计划卡；approve 提交 `graph_rev+graph_hash` CAS；force-accept 仅 `max_revisions=8` 时返回合法修订+degraded |
| `/work contract clarify/approve/change <id>` | 新增 | 提供 | 合同/澄清卡；批准绑定 `approved_hash`，变更需重新审批 |
| `/work pause/resume <id>` | 新增 | 提供 | 独立调度控制 `run.pause`/`run.resume`（经 `work.command`），带 expected_revision/expected_owner_epoch CAS；工具执行中途禁止 |
| `/work run-now/accept/abandon <id>` | 新增 | 提供 | 调度面；run_now 的 AlreadyRunning 由用户选排队/打断；accept/abandon 仅等验收态 |
| `/work approvals [--all]` | 现有 | 提供 | 打开审批中心；`--all` 含已决策（只读审计） |
| `/work approve <approvalId> [--decision-seq]` | 现有 | 改造 | 只允许在审批卡/中心内执行；命令行形式需带 `--decision-seq`，否则拒绝 |
| `/work deny <approvalId> [--reason]` | 现有 | 改造 | 同上；默认动作，建议填原因；批量仅 Reject 且限当前页 |
| `/work board` | 新增 | 提供 | 进入 `F2` 工作台（alt screen） |
| `/work inbox [--all] [--read <id>] [--ack <id>]` | 新增 | 提供 | 收件箱；`read`≠`ack`，ack 不等于解决（R93/M29）；批量决策不在收件箱 |
| `/work return` | 新增 | 提供 | 打开 ReturnView：续跑 / 查看全部 / 忽略（本地）；不自动切换 |
| `/work receipts [id]` | 新增 | 提供 | 回执列表；展开见证据 |
| `/work evidence <eid> [--layer 1/2/3]` | 新增 | 提供 | 按 R67 分层读取；显示 Manifest 引用、哈希与只读 |
| `/work facts [id] [--review]` | 新增 | 提供 | 事实版本与待复核；`correct`/`invalidate` 走命令，`--review` 只看 `needs_review` |
| `/work budget [id] [--top-up/--accept-partial/--wait/--release]` | 新增 | 提供 | 预算账本与四级配额；默认只读，四个 BudgetBlocked 动作显式执行 |
| `/work compile [id]` | 新增 | 提供 | CompileReport 元数据；不展示被丢弃原文 |
| `/work subpm [id]` | 新增 | 提供 | Sub-PM 树（深度 1）；子 Work 只读下钻 |
| `/work handoff [id]` | 新增 | 提供 | 查看/生成交接包（04 D6 五段 + 全量字段）；不自动跨 Work 套用 |
| `/work memory [--pending/--show <id>/--search <q>/--why <id>]` | 新增 | 提供 | 记忆读取；写入走 `memory.candidate.promote`/`memory.candidate.discard`（v3 无 `memory.approve`/`memory.suppress`/`memory.delete`） |
| `/work pin <id>` / `/work unpin <id>` | 新增 | 提供 | 调度 pin，最多 3 个（10）；不是焦点 |
| `/work link [--copy]` | 新增 | 提供 | 生成 `kiana://work/<uid>` 深链；接收侧只预选，不自动切焦点 |
| `/work focus` | 新增 | 提供 | 显示当前焦点、`FocusResolution`、lease 持有者、epoch；不改变状态 |
| `/work schedule/profile/workspace/portfolio/grants/recovery/connector/audit/model/integration` | 新增 | 按 D3A | 扩展入口；未接入项只能显示“未接入 · 阶段 · 文档链接”（M28） |

**命令通用规则。** 所有写命令在 TUI 中都要显示“将对哪个 Work/哪个 revision 生效”；带 `idempotency_key`；失败按结构化错误显示建议动作；不提供“静默重试并写回”的选项。

### 7.2 快捷键与冲突核对

候选键集合的核对方法：读取 `crates/kiana-tui/src/keybindings.rs:68` 的 47 个 `tui.*` id 与 `crates/kiana-config/src/keybindings/mod.rs` 的 `app_keybindings_for` 默认表（`mod.rs:234–406` 注册 44 个唯一 `app.*` id；`mod.rs:47/198/211/414` 注释里的 43 是 TS 溯源陈旧值，另开代码修复，回归测试按 44 断言）；当前两表只有 `app.session.preview` 绑定 `f3`（`mod.rs:350`），其余功能键 `f1/f2/f4–f12` 未被占用；`alt+1..9` 未被占用。下列新增键必须由回归测试同时断言“不覆盖任何已有 id”。

| 键 | 作用域 | 动作 | 说明 |
|---|---|---|---|
| `F2` | 全局 | 打开/关闭工作台（alt screen） | 与 `F3 session.preview` 相邻但不同键 |
| `F4` | 全局 | 收件箱 | 有未读时角标；不抢输入焦点 |
| `F5` | 全局 | 审批中心 | 只列审批，不混入通知 |
| `F6` | 工作台 | 证据面板 | 内联模式下等价 `/work evidence` |
| `F7` | 工作台 | 预算 | 只读 |
| `F8` | 工作台 | 事实与 needs_review | 只读 |
| `F9` | 工作台 | Sub-PM 树 | 只读下钻 |
| `F10` | 工作台 | 记忆候选 | 接受/拒绝需确认 |
| `alt+1..9` | 全局 | 切换到第 N 个候选 Work | 仅在 `FocusResolution::Required` 时列出前 9 个候选；等价显式 `/work use`，仍需 lease |
| `Enter` | 列表/卡片 | 打开详情 | 在审批卡上不是“允许”，只打开详情 |
| `a` / `A` / `d` / `v` / `e` / `w` / `R` / `f` | 审批卡聚焦时 | 允许一次 / 本 Work 内允许 / 拒绝 / 查看绑定 / 改参 / 等待 / 重启 / FullAccess | 仅在卡片获得焦点时生效；暂停不在卡片内，入口在 Work 头调度徽标；输入框内仍是普通字符 |
| `j` / `k` | 列表 | 下/上 | 与编辑器方向键一致；不改变全局键位 |
| `g` / `G` | 列表 | 首/尾 | 仅在非输入状态 |
| `y` | 卡片 | 复制对象定位（content-addressed） | 不复制正文，避免 ANSI 与隐私问题 |
| `Esc` | 覆盖层 | 关闭覆盖层；无覆盖层时沿用 `app.interrupt` | 需要显式优先级测试，避免误中断 |
| `?` | 全局 | 帮助/键位表 | 与现有帮助入口一致 |

**已占用键（不得复用，节选）。** `ctrl+p`：`app.model.cycleForward`（`mod.rs:254`）、`app.session.togglePath`（`:341`）、`app.models.toggleProvider`（`:362`）；`ctrl+s`：`app.thinking.save`（`:251`）、`app.session.toggleSort`（`:346`）、`app.models.save`（`:357`）；`ctrl+a`：`app.models.enableAll`（`:358`）且是编辑器行首；`ctrl+r`：`app.session.rename`（`:349`）；`ctrl+o`：`app.tools.expand`（`:267`）；`ctrl+t`：`app.tools.toggle`（`:270`）；`ctrl+x`：`app.editor.external`/`app.models.clearAll`（`:281`/`:359`）；`ctrl+g`：`app.editor.external`（`:278`）；`ctrl+d`：`app.exit`/`app.session.delete`；`ctrl+z`：`app.suspend`；`shift+tab`：`app.thinking.cycle`（`:248`）；`Esc`：`app.interrupt`（`:234`）；`F3`：`app.session.preview`（`:350`）。

**冲突处理决定。** 不重绑定任何现有键；Workbench 新增键一律使用功能键与 `alt+数字`。若用户已自定义占用这些键，启动时检测并降级为斜杠命令，同时在 `?` 中显示冲突项，不静默覆盖。`Esc` 的优先级为：审批卡/覆盖层 > 选择器 > 全局中断；该优先级必须在 `keybindings` 冲突测试中固定。

**不可用键的等价路径。** 部分终端会拦截 `F2`/`F10` 或吞掉 `Alt`（macOS Terminal、SSH、tmux）。每个快捷键都必须有斜杠命令等价物：`/work board`、`/work inbox`、`/work approvals`、`/work evidence`、`/work budget`、`/work facts`、`/work subpm`、`/work memory`、`/work use <id>`。`?` 帮助页同时列出键位与命令，二者不得只实现其一。

## 8 数据结构与接口草图

以下为**草图**，用于锁定字段与边界，不是最终代码。所有类型不直接 `derive(Serialize)` 后交给 `serde_json`；编码统一走 `kiana-json`（与 `event_feed.rs:356` 的 `kiana_json::js_object::stringify` 一致）。

### 8.1 终端侧 view model（仅 UI，不上线）

本节是 TUI 的**本地 view model**：只服务于渲染、输入与本地状态，**不是 wire schema，不参与 fixture/golden，不直接序列化上线**。wire 类型名与字段一律以 WP21 v2 为准（§6.2 帧、§6.3 hello、§6.5/§6.5.1 前台模型、§6.7 读面、§6.12 `UiError`）；本模块不另定义第二套协议类型。UI 内部可保留便于渲染的形状（`Option`、`*View` 枚举），但跨边界时必须由 `crates/kiana-session-core/src/work_protocol.rs` 的 wire 类型转换。

```rust
// 新增：crates/kiana-interactive/src/workbench/model.rs
pub struct WorkbenchViewModel {
    pub schema_version: u32,
    pub watermark_seq: u64,         // 本地持有的水位；wire 快照 payload 的同名字段由 WP21 §6.5 定义，snapshot_seq 仅 deprecated 只读别名，不落 fixture
    pub server_time_ms: i64,        // 只用于显示倒计时
    pub focus: FocusView,
    pub work: Option<WorkHeaderView>,
    pub candidates: Vec<WorkCandidateView>, // 03 FocusCandidate 的预览；只预览不切换，客户端不重排
    pub inbox: InboxBadgeView,              // 只有计数；条目标从 03 拉取（M1/M23）
    pub obligations: Vec<ObligationView>,   // 来自 return_view.get 的 acceptance 段（或单独 acceptance.get）；不在 ForegroundSnapshot
    pub budget: Option<BudgetView>,
    pub degradation: DegradationView,       // 终端能力 L0..=6（本模块 D11），不是 R48 预算降级；含丢失能力列表
    pub pending: Vec<PendingWriteView>,     // 仅显示，不参与合并
}

pub struct FocusView {                    // UI 投影；wire 的 focus 必填，见下
    pub resolution: FocusResolutionView, // None | Applied | Required{candidates} | RepairRequired{reason, observed}
                                         // wire 里 None 的唯一合法形状是 {"resolution":"none"}，不是 null/缺省/字符串
    pub work_uid: Option<String>,        // 仅 Applied 时有值
    pub focus_epoch: Option<u64>,
    pub owner_client_id: Option<String>,
    pub owner_kind: Option<ClientKind>,  // Tui | Desktop | Headless | DaemonRpc | Extension | Test
    pub lease_expires_at_ms: Option<i64>,
    pub read_only: bool,                 // 本端是否持有写租约
}   // Conflict 不是 view 状态：它是命令响应错误，由命令层显示

pub struct PendingWriteView {
    pub idempotency_key: String,
    pub command: String,
    pub state: PendingWriteStateView,    // held / unknown / failed / committed，与桌面端同名
    pub submitted_at_ms: i64,
    pub trace_id: Option<String>,
}

pub enum PendingWriteStateView { Held, Unknown, Failed, Committed }

pub struct WorkHeaderView {
    pub work_uid: String,
    pub work_id: String,
    pub title: String,
    pub lifecycle: WorkLifecycleView,       // L4：10 值 + Unknown
    pub acceptance: AcceptanceView,         // L3
    pub last_receipt: Option<ReceiptSummaryView>, // L2
    pub run_terminal: Option<RunStateView>, // L1：Pending/Running/AwaitingApproval/Terminal(5 值)
    pub scheduling: SchedulingBadgeView,    // scheduling.pause（R42），不是审批动作
    pub identity: WorkIdentityView,         // WorkHeaderV2 + WorkScopeHeader/ViewerAccess，只读
    pub contract_ref: Option<String>,
    pub parent: Option<String>,
    pub reference: WorkReferenceView,       // owned / read_only / detached
    pub plan_done: u32,
    pub plan_total: u32,
    pub workers_running: u16,
    pub workers_total: u16,
    pub subpm_running: u16,
    pub subpm_total: u16,
    pub facts_total: u32,
    pub facts_needs_review: u32,
    pub revision: u64,
    pub watermark: u64,
}

pub struct SchedulingBadgeView { pub pause: PauseStateView } // None | Requested | Paused
pub struct WorkIdentityView {           // 只读，不提供编辑入口
    pub tenant_id: String, pub owner_principal_id: String, pub created_by_principal_id: String,
    pub visibility: VisibilityView, pub owner_epoch: u64, pub identity_event_seq: u64,
    pub migration_unattributed: bool, pub viewer_access: ViewerAccessView, // Owner/TenantRead/Granted
}
```

**与 wire 的边界。** `WorkHeaderView` 是 `work.header` 详情面板的 UI 投影，不是 `work_views[]` 元素；列表项只能使用 WP21 §6.5.1 的 `WorkForegroundView`（固定 11 字段）。`FocusView`、`PendingWriteView`、`inbox`、`budget`、`degradation` 同样仅 UI，不序列化、不参与 fixture/golden。

**四层枚举的唯一来源。** 下列枚举只在此定义一次，D2/§8.2/§8.3 只引用不重复；未知值一律 `Unknown(String)`，原样显示：

```rust
pub enum RunStateView { Pending, Running, AwaitingApproval, Terminal(TerminalView) }
pub enum TerminalView { Success, Failed, TimedOut, Cancelled, Interrupted }
pub enum WorkLifecycleView { Open, Running, AwaitingApproval, Submitted, Accepted,
    UserAcceptedUnverified, NeedsManualReconciliation, Rejected, Closed, Archived }
pub enum ReceiptStatusView { Completed, Partial, Failed, Cancelled, Interrupted }
```

**枚举映射规则。** 协议字符串 → 视图枚举，未知值一律落到 `Unknown(String)` 并原样显示，不 panic、不猜测（R9/R40）。`WorkLifecycleView` 覆盖 `Open/Running/AwaitingApproval/Submitted/Accepted/UserAcceptedUnverified/NeedsManualReconciliation/Rejected/Closed/Archived`；`AcceptanceView` 的 `verdict` 为 `Passed/Failed/Unverified`，`gate` 为五值枚举，`reason_code` 保留原文以便审计。

### 8.2 卡片与对象视图

```rust
pub enum WorkCard {
    PmDecision(PmDecisionView),
    Plan(PlanCardView),
    Contract(ContractCardView),
    Receipt(ReceiptView),
    Evidence(EvidenceHandleView),
    Fact(FactStateView),
    Acceptance(AcceptanceView),
    Question(QuestionView),
    Approval(ApprovalCardView),
    Handoff(HandoffView),
    Memory(MemoryCandidateView),
    Scheduler(SchedulerCardView),
    Recovery(RecoveryCardView),
    Notice(NoticeView),
}

pub struct CardMeta {
    pub object_id: String,
    pub work_uid: String,
    pub revision: u64,
    pub seq: u64,
    pub source_module: &'static str, // "15" / "16" / ...，用于 R102 显示来源
}

pub struct ReceiptView {
    pub meta: CardMeta,
    pub status: ReceiptStatusView,   // L2：Completed | Partial | Failed | Cancelled | Interrupted
    pub verdict: Option<VerdictView>, // L3：Passed | Failed | Unverified；无验收时为空
    pub gate_outcome: Option<GateOutcomeView>, // L3 五值
    pub conclusion_kind: ConclusionKindView, // 7 类，取值来自 02/08
    pub summary: String,
    pub changed_files: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub commit: Option<String>,
    pub evidence: Vec<EvidenceHandleView>,
    pub unknowns: Vec<String>,
    pub applies_to: AppliesToView,   // graph_rev + hash + fact versions
}

pub struct EvidenceHandleView {
    pub meta: CardMeta,
    pub evidence_id: String,         // content-addressed
    pub media_type: String,
    pub bytes: u64,
    pub collected_at_ms: i64,
    pub tiers_read: u8,              // 0..=3，R67
    pub capture_status: CaptureStatusView, // Complete/Truncated/Partial/Opaque/Collected（15）
    pub availability: EvidenceAvailabilityView, // Available/Moved/Stale/Missing（03）
    pub legacy: bool,                // LegacyEvidence：永久 Unverifiable，不可提升（R68）
}

pub struct ApprovalCardView {
    pub meta: CardMeta,
    pub approval_id: String,
    pub status: ApprovalStatusView,  // 9 状态，未知落 Unknown
    pub decision_seq: u64,
    pub deadline_at_ms: i64,
    pub action_summary: String,
    pub reversible: ReversibilityView,
    pub blast_radius: BlastRadiusView, // repo/network/external/irreversible
    pub binding_digest: String,        // 16 字段的摘要，完整绑定按需拉
    pub secret_use: Option<SecretUseView>, // 仅 purpose/scope/expires
    pub risk: RiskView,
    pub pm_reason: String,
    pub claimed_by: Option<String>,
}

pub struct PlanCardView {
    pub meta: CardMeta,
    pub plan_id: String,
    pub graph_rev: u64,
    pub graph_hash: String,          // 与 PlanDocument 同修订同 hash（06）
    pub document: String,            // PlanDocument 正文（审批叙述）
    pub max_revisions: u8,           // 8
    pub degraded: bool,              // 仅 force-accept 返回合法修订时置位
}

pub struct ContractCardView {
    pub meta: CardMeta,
    pub contract_id: String,
    pub approved_hash: Option<String>, // 批准绑定 approved_hash
    pub questions: Vec<ClarificationQuestionView>, // 1–3 问题，每题 2–4 选项 + default_action
}

pub struct SchedulerCardView {
    pub meta: CardMeta,
    pub pause: PauseStateView,               // None | Requested | Paused
    pub occurrence: OccurrenceStateView,     // 10 的 9 态
    pub admission: AdmissionDecisionView,    // Admit/PartiallyAdmit/Degrade/Queue/Reject
    pub eta: EtaBucketView,                  // Immediate/Short/Medium/Long/Unknown
    pub reject_reason: Option<RejectReasonView>, // 9 值
    pub degrade_action: Option<DegradeActionView>, // 三值
}

pub struct RecoveryCardView {
    pub meta: CardMeta,
    pub proposal_id: String,
    pub actions: Vec<RecoveryActionView>,    // 20 的 9 个 ProposalAction
    pub expires_at_ms: Option<i64>,
}
```

`OccurrenceStateView` 九态：Pending/Ready/Launching/Running/Settled/Skipped/Missed/Unknown/Canceled；`RejectReasonView` 九值：QuotaExceeded/MemoryHardLimit/PoolUnavailable/QueueFull/DeadlineUnreachable/WorkNotRunnable/ParallelUnsupported/CapabilityDenied/SchedulerNotLeader；`DegradeActionView` 三值：ReduceWorkers/DelayPrefetch/LowerModelClass；`RecoveryActionView` 九值：Resume/RetryStep/MarkExecuted/MarkNotExecutedAndRetry/Abandon/RestoreWorkspace/ReviewLateResult/Defer/Escalate。以上分别引自 10 D6 与 20 的 ProposalAction，不在此重复定义。

`QuestionView` 必须含 1–3 个问题、每题 2–4 选项、`default_action`（R20）；`HandoffView` 直接渲染 04 D6 的 `HandoffPacket` 全字段（severity/summary/done/not_done/risks/next_actions/unknowns/evidence/assumptions/do_nothing/source_version/receiver_synthesis），界面按五段分组：状态/严重度、摘要、待办、风险、下一步；`MemoryCandidateView` 含来源证据与适用范围。所有 `meta.seq` 参与去重与排序，不依赖客户端时间。`ReceiptView.verdict`/`gate_outcome` 只用于显示，证据判定 ≠ 验收决定；验收唯一入口是 `AcceptanceView`（16）。

### 8.3 协议命令与事件（对齐 WP21）

**本模块不定义 wire schema。** 帧、事件、快照、命令、错误与 hello 的类型名和字段一律引用 WP21 v2：§6.2 传输与帧、§6.3 hello、§6.5/§6.5.1 前台模型、§6.7 读面（含 `ReturnView`）、§6.12 `UiError`。本节只列 TUI 消费的类型名、命令入口与本地包装，字段拼写与形状不在此另立。

命令名与参数**逐字取自** `ui-contract.md` §2.1–§2.8；本模块不新增命令。`CommandBody` 是封闭枚举：下表列出 UI 直接触发的高风险命令，其余变体由契约命令表生成，反序列化期拒绝表外 `name`，并有测试断言“枚举 name 集合 == 契约表”。

```rust
/// 本地 envelope 视图：仅 TUI 构造命令/读取事件时使用，不直接序列化。
/// wire 帧形状以 WP21 v2 §6.2 为准：
/// - command: {v, schema_version, kind:"command", id, method, params}
/// - result:  {v, schema_version, kind:"result", id, result}
/// - error:   {v, schema_version, kind:"error", id, error}
/// - event:   15 字段事件信封（不含传输代际 v）：
///   schema_version/kind/type/work_uid/contract_hash/revision/owner_epoch/seq/
///   watermark/origin/ids/invalidates/evidence_refs/payload/trace_id
pub struct EnvelopeView {
    pub schema_version: u32,
    pub kind: String,                // command / result / error / event
    pub id: Option<String>,          // command/result/error 帧的关联 id；事件帧无
    pub work_uid: Option<String>,    // 会话级事件为空串 ""，不得用 null 或省略
    pub contract_hash: Option<String>,
    pub revision: Option<u64>,
    pub owner_epoch: Option<u64>,
    pub seq: Option<u64>,
    pub watermark: Option<u64>,
    pub origin: String,              // 只读：服务端填 srv 或 client:<id>；客户端提交的 origin 一律忽略
    pub trace_id: Option<String>,
}

pub struct WorkbenchCommand {
    pub envelope: EnvelopeView,
    pub body: CommandBody,
    pub idempotency_key: String,     // 所有写命令必填；§8.1 的 PendingWriteView 按它关联
}

pub enum CommandBody {
    FocusUse { work_uid: String, expected_focus_epoch: u64 }, // /work use, alt+N；无 client_id
    InboxRead { ids: Vec<String>, dedup_key: Option<String> },
    InboxAck { ids: Vec<String>, dedup_key: Option<String> }, // 已读 ≠ 已处理（M29）
    AttentionClaim { request_id: String },                    // wire 只提交 request_id
    AttentionResponse { request_id: String, claim_epoch: u64, outcome: String, answer: Option<String> },
    NotifyAck { id: String, fact: AckKindView },              // seen | dismissed | acted
    ApprovalDecide { approval_id: String, decision_seq: u64, decision: ApprovalDecisionView,
                     scope: Option<ApprovalScopeView>, reason: Option<String> },
    SetRunControl { work_uid: String, action: RunControlView,   // 经 work.command
                    expected_revision: Option<u64>, expected_owner_epoch: Option<u64> },
    RunNow { work_uid: String, expected_revision: Option<u64>, expected_owner_epoch: Option<u64> },
    AcceptanceClose { work_uid: String, acceptance_key: String },
    AcceptanceReconcile { work_uid: String, acceptance_key: String },
    AcceptanceAcceptUnverified { work_uid: String, acceptance_key: String },
    // 其余契约命令（plan/contract/budget/fact/workspace/recovery/egress/memory/portfolio/connector…）
    // 由 §2.1–§2.8 的命令表生成同名变体；表外 name 一律拒绝
}

pub enum ApprovalDecisionView { AllowOnce, AllowAlways, Deny } // wire：allow_once|allow_always|deny；19：Pause 不进 decision
pub enum ApprovalScopeView { Session, Local, Project }         // wire：session|local|project
pub enum RunControlView { Pause, Resume }
pub enum AckKindView { Seen, Dismissed, Acted }                 // wire：seen|dismissed|acted；27；Acted 由跳转后在审批页决策产生
```

**命令与事件规范表。** 第一列是 `ui-contract.md` §2.1–§2.8 的入口名（原文照抄）；wire `name` 由共享 crate 的注册表生成同名常量，两端逐字引用，不在各端手写字符串。所有 body 均含 envelope 与 `idempotency_key`，下表只列业务字段。

| 契约入口（§2） | body 业务字段 | 约束 |
|---|---|---|
| `/work use`（focus.use） | work_uid、expected_focus_epoch | owner_client_id 由服务端按连接填写，body 不传；CAS 失败 `E_CONFLICT{reason:"focus_epoch_mismatch", current}` |
| inbox read / inbox ack | ids[]、dedup_key? | 批量；读 ≠ 处理（M29） |
| `kiana.attention.claim` / `.response` / `.timeout` | claim：request_id / response：request_id、claim_epoch、outcome、answer? / timeout：request_id、claim_epoch? | claim 60s、心跳 20s；timeout 走默认动作；claim_epoch 只来自服务端 |
| `notify.ack` | id、fact = seen\|dismissed\|acted | 未读只由 Seen 清除 |
| `approval.decide` | approval_id、decision_seq、decision = allow_once\|allow_always\|deny、scope? = session\|local\|project、reason? | 绑定 digest 且 decision_seq 单次 CAS；Pause 不在此 |
| `run.pause` / `run.resume`（经 work.command）/ `run_now` | work_uid、expected_revision、expected_owner_epoch / work_uid | 安全点 CAS；工具执行中途禁止 pause |
| plan approve / plan reject / plan diff / force-accept | work_uid、graph_rev、graph_hash | 双表示同 revision/hash；force-accept 仅 max_revisions=8 时返回合法修订 + degraded |
| contract clarify / contract approve / change request | request_id、answers[] / contract_id、approved_hash / change_kind、choice = Amend/Fork/Ask | hash 不符拒绝；变更需重新审批 |
| acceptance submit / prove / replan / close / reconcile / accept-unverified | work_uid、acceptance_key | Accepted/Rejected 只由 gate；accept-unverified 仅用户且二次确认 |
| budget top-up / accept-partial / wait / release | work_uid、amount_micro_usd?、mode | 对应 BudgetBlocked 四动作；accept-partial 导致 Unverified |
| fact correct / grant / candidate review | fact_id、patch / scope / decision = Admit/Annotate/Suppress/ForceReRead | 不改历史版本 |
| workspace bind / lease / merge / re-probe | root_set、scope / writer_token / conflict_resolution / hint | 只能收紧；不自动解决冲突 |
| egress approve / declassify / view raw | request_id、decision / taint_grant / nonce | raw 只包裹展示，不执行其中内容 |
| recovery apply / mark / abandon / restore / replay / clear | proposal_id、action、expected_revision? | MarkExecuted 与 MarkNotExecutedAndRetry 互斥；过期拒绝 |
| memory correct / delete / suppress / approve / grant | entry_id、patch / deletion_kind / proposal_id / scope | TombstoneV2 + DeletionReport；PINNED 不可删 |
| portfolio relate / claim / pin / status / merge / split | work_uid、relation / resource、witness / pin | pin 只改 overlay，不改变 focus |
| connector install / reauth / disconnect / revoke / retry / audit export | connector_id、pkce / effect_id、intent_digest、approval_id | 不可逆审批一次性绑定，过期失效 |

**事件。** 不新增与 03 并行的第二条通道。TUI 只消费：

- `foreground.snapshot` 的 payload 按 WP21 v2 §6.5 固定为 `{schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`：
  - `focus` 必填 `FocusResolution` 对象，不得为 `null`、缺省或字符串；`None` 的唯一合法形状是 `{"resolution":"none"}`，`Required` 时 `candidates` 非空。
  - `work_views` 是 `Vec<WorkForegroundView>`（WP21 §6.5.1 固定 11 字段：`work_uid/header_revision/lifecycle/run_terminal/last_receipt_status/acceptance/budget_summary/attention_summary/timeline_cursor/as_of_seq/incomplete`），不得用 `WorkTimelineView` 或 `WorkbenchView` 作元素；`WorkTimelineView` 只走 `detail.read kind=timeline`，且必须先在 manifest 增加 `timeline` kind（WP21 §6.5.1/§6.7 现有白名单尚未包含；未改 manifest 前不得上线），`WorkbenchView` 仅是桌面 UI 聚合（`workbenchView`），不上线。
  - `inbox_counts` 的键固定为 `receipt/failure/needs_user/approval/unread`；顶层与每个 `work_views[]` 元素都有 `incomplete`，裁剪或未知枚举时置真。
  - `obligations` 不在 snapshot，改由 `return_view.get` 的 `acceptance` 段（或 `acceptance.get`）读取。
- `ForegroundDelta { from_seq, to_seq, events: Vec<ForegroundEvent> }`；delta 只含事件，不含状态字段清单。wire 事件类型固定五类且 snake_case：`focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`；UI 本地枚举 `FocusChanged/EntryAppended/InboxAdded/InboxRead/ReceiptStatusChanged { status }` 只在边界映射（status 取 L2，见 03 D8）。审批、验收、事实变化经 `entry_appended` 引用 + 按需 `detail.read`，不新增第六类。
- 重取规则：`from_seq != last_seq` → 重取 snapshot；事件数超过 `hello.limits.event_retention` 或单帧超过 `max_line_bytes`（当前配置对应 >500 事件或 >1 MiB）→ 重取 snapshot。阈值一律读 limits，不写死。
- 通知不另建模型：27 的投递结果落为 03 `InboxItem`；确认走 `notify.ack { id, fact: seen|dismissed|acted }`。未读数只由 Seen 清除，Dismissed 不影响未读，Acted 单独展示（M29）。
- 对象详情按需读取：`work.header`、`receipts.list/get`、`evidence.list/get`、`facts.list`、`inbox.list` + `detail.read{kind:"approval"}`、`sub_pm.tree`、`portfolio.list`；详情读取返回 `{view, as_of_seq, source_version}`，不推进 watermark。
- 错误帧只带 WP21 manifest 注册的 `code`（`E_*`）与 `message/retryable/data`；冲突统一为 `E_CONFLICT`，`data.reason` 给稳定原因（如 `focus_epoch_mismatch`），`data.current` 给服务端当前值。TUI 需要处理 `E_RESYNC_REQUIRED`、`E_CAPABILITY_DENIED`、`E_NOT_FOUND`、`E_RATE_LIMITED`、`E_UNSUPPORTED_SCHEMA`、`E_INVALID_PARAMS` 等，不出现小写裸名或 `unsupported_version`。UI 显示前按 §6.12 映射为 `UiError` 八字段（`state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`）；`actions[]`/`severity` 只是 `message_key` 驱动的本地渲染映射，不是协议字段。

**握手（按 WP21 v2 §6.3）。** 每个连接的第一帧必须是 `hello`，成功后才能发其它命令。请求固定为：

```json
{"method":"hello","params":{
  "protocol":{"min":1,"max":1},
  "protocol_schema":{"min":3,"max":3},
  "client":{"purpose":"tui","locale":"zh-CN"},
  "features":["foreground.v3","detail.read","approval.cas"],
  "token":null
}}
```

请求里不提交 `client_id/principal_id/tenant_id`、`capabilities` 或 `last_seq`（身份、能力与水位都由连接/服务端决定）；stdio 连接用宿主令牌填 `token`，其余为 `null`。成功结果包含 `protocol`、`protocol_schema`、`server{name,version,build}`、`identity{client_id,principal_id,tenant_id,purpose,expires_at_ms}`、`capabilities[]`、`features[]`（服务端授予的子集）、`locale`、`limits`、`server_time_ms`、`last_seq`、`ack_watermark`、`legacy_projection`。

- `min > 3` → `E_PROTOCOL_VERSION`（`data{supported:{min:3,max:3}}`）后关闭；第二次 `hello` → `E_ALREADY_INITIALIZED`；缺 `protocol_schema` 或 `max < 3` → legacy 投影（`schema_version:1`、`legacy_projection:true`，只发旧事件帧与旧响应形状）。
- `limits` 共 11 键且一律 snake_case：`max_line_bytes/max_in_flight/heartbeat_ms/approval_ttl_ms/event_retention/attachment_bytes/diff_bytes/snapshot_max_works/delta_max_events/delta_max_bytes/preview`。其中前四项可协商，服务端只下调并回显 `effective_limits`；TUI 一律读服务端值，不写死常量。
- 错误码统一为 manifest 的 `E_*` 注册表（如 `E_INVALID_PARAMS`、`E_UNSUPPORTED_SCHEMA`、`E_CAPABILITY_DENIED`、`E_RATE_LIMITED`、`E_TOKEN_INVALID`），不出现小写裸名；展示时再按 §6.12 的 `UiError` 八字段映射。
- 首先校验 `schema_version`/`contract_hash`，不匹配进入只读并提示升级。未知 `kind` 记一条“本端不支持”并继续。

### 8.4 与桌面端共用同一份线格式

不再维护桌面侧 TS 类型副本。wire 类型以 WP21 v2 为唯一来源：四类帧与 15 字段事件信封（§6.2）、`ForegroundSnapshot/ForegroundDelta`（§6.5）、`WorkForegroundView`（§6.5.1）、`ReturnView` 七字段（§6.7）、`UiError` 八字段（§6.12），以及 §1 契约对象与各 Card；Rust 落地统一在 `kiana-session-core/src/work_protocol.rs`，编码走 `kiana-json`。`EnvelopeView` 与 `WorkbenchViewModel` 都**不是 wire 类型**，只是 TUI 本地投影（快照 + `work.get` + 本地 UI 状态），仅 UI、不上线，不参与 fixture/golden 形状；TUI 与桌面端各自做这样的 view-model 映射。契约测试共用同一份 JSON fixture，断言字段名、类型、键序与 `watermark_seq` 的表示；`seq`/`watermark`/`*_epoch` 一律 u64，JSON 侧按 JS number 表示（输出受 2^53 限制，超出由 `kiana-json` 报错），两端禁止用 string 承载。模块 31 的 TS 类型由该 schema 生成，不手写。

**跨端字段约定（模块 31 须同此）。** 协议字段一律 snake_case，禁止 `schemaVersion/sessionId/watermarkSeq/inboxCounts/workViews/fromSeq/toSeq/lastSeq/maxLineBytes/eventRetention/expectedFocusEpoch` 进入 wire、fixture 或 golden；UI 内部模型可 camelCase，但必须在边界转换。焦点租约 CAS 的唯一名字是 `expected_focus_epoch`（focus.use/renew/release 一致），`expected_epoch` 只用于 02 D6 Work claim；`run.pause`/`run.resume` 与 `run_now` 用 `expected_revision`/`expected_owner_epoch`；错误对象唯一 schema 是 WP21 v2 §6.12 八字段 `UiError`（`state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`），`actions[]`/`severity` 只能由 `message_key` 驱动本地渲染，不序列化、不进 fixture。`work_views` 的 wire 元素类型只能是 `Vec<WorkForegroundView>`；桌面的 `WorkbenchView` 是纯 UI 聚合，改名 `workbenchView`，不序列化、不进 fixture/golden。

### 8.5 进程内集成

- 新增 `WorkbenchStore`，由 `kiana-interactive` 主循环以 `Rc<RefCell<_>>` 持有；所有更新在 `LocalSet` 上执行，不跨线程。
- 订阅任务由 `CancellationToken` 取消；断线重连用同一 token 的 child，退出时先取消再 flush 渲染。
- 渲染实现 `Component::render(width)`，复用 `main_screen` 的 diff 与 `compute_line_diff`；不新起渲染循环，沿用宿主 10ms pump。
- 输入事件先经 Workbench 的键位优先级，再落到编辑器；任何 Workbench 覆盖层打开时，编辑器不接收 `a/d` 等单键。

## 9 与 Desktop 的对等与跨端交接

### 9.1 对等表

本表是两端对等结论的唯一来源（ID 固定 P01–P18，模块 31 §9.1 只引用不另写结论）。判定只允许五个代码：`same` / `desktop-enhanced` / `gap` / `tui-only` / `desktop-only`。

| ID | 能力 | TUI（本模块） | Desktop（模块 31） | 判定 |
|---|---|---|---|---|
| P01 | Work 头与四层状态 | 两行状态带 + `/work status`；run_terminal/receipt/verdict/lifecycle 分栏 | 顶部卡片 + 详情页 | same |
| P02 | 会话/时间线 | 单一主区，线性 | 多栏 + 富文本 | desktop-enhanced |
| P03 | 收件箱/ReturnView | F4 列表 + 续跑/查看全部/忽略 | 侧栏列表 + 返回卡 | same |
| P04 | 审批卡与审批中心 | 覆盖层，a/A/d/v/e/w/R/f；不在通知内决策 | 模态框 + 按钮；同样只跳转预选（R94） | same |
| P05 | 完整绑定与改参 | 全屏文本（v/e），16 字段 | 可折叠分组 + diff | desktop-enhanced |
| P06 | 证据与分层读取 | 4K/64K/32K 分层只读，CaptureStatus/四态 | 富渲染 + diff 视图 | desktop-enhanced |
| P07 | 事实与 needs_review | 列表 + 版本历史 | 图/列表 | same |
| P08 | 验收三态与 GateOutcome | 固定词汇（Verdict+GateOutcome） | 同字段 | same |
| P09 | 预算与账本 | 一行 + 分项，四动作 | 图表 + 四动作 | desktop-enhanced |
| P10 | CompileReport | 元数据列表 | 同 | same |
| P11 | Sub-PM 树 | 可折叠一层 | 树 + 详情 | same |
| P12 | 记忆候选 | F10 / 收件箱 | 卡片 | same |
| P13 | handoff 一分钟视图 | 04 D6 五段 + HandoffPacket 全字段 | 同 | same |
| P14 | 通知投递与 ack | 终端内 + OSC 9（可选），Seen/Dismissed/Acted | 系统通知 + 托盘，同 AckKind | desktop-enhanced |
| P15 | 多端 focus lease | 显式接管，服务端 epoch | 同 | same |
| P16 | 计划/合同结构化审阅 | 计划卡文本 diff + CAS 按钮 | 图视图 + diff | desktop-enhanced |
| P17 | 桌面窗口/富媒体/多栏 | 无 | 原生窗口、图片/视频内联 | desktop-only |
| P18 | 替代屏工作台与终端降级 | F2 alt screen、L0–L6 降级 | 无 | tui-only |

**G 清单。** 全库唯一的缺口登记在 §11.1（G1–G11）；本表出现 `gap` 时必须引用具体 G 编号。当前无 `gap` 行，P17/P18 是明确的产品差异，不登记为缺口。

**对等测试**：同一组 `ForegroundSnapshot` fixture 分别喂给 TUI 快照测试与 Desktop 组件测试；两端的“对象→状态词→可执行操作”必须一致，任何差异必须命中上表代码，否则测试失败。

### 9.2 跨端交接流程

1. Desktop 持有焦点（`focus_epoch=e1, owner=desktop-1`）。TUI 打开同一 Work，显示“只读：焦点在 desktop-1”。
2. 用户在 TUI 按 `alt+N` 或 `/work use w-8f3a`，TUI 发 `focus.use { work_uid, expected_focus_epoch: e1 }`；owner 取自连接注册，不在 body 传。
3. daemon 原子地把 epoch 增到 `e2`、owner 改为 TUI，并向两端发 `ForegroundDelta(FocusChanged)`；Desktop 收到后变只读并显示“焦点已转到 TUI”。
4. 反向（TUI→Desktop）走同一流程；任一时刻只有一个写者。审批决策不受焦点限制，但仍以 `decision_seq` CAS 为准，先到者生效，后到者看到 `E_CONFLICT{current}`。
5. 交接包：TUI 用 `/work handoff` 生成 04 D6 `HandoffPacket`，Desktop 收到 `InboxAdded`；接手方用 02 D6 `ClaimOwner{work_uid, expected_epoch, lease_ms}` CAS，再执行 `takeover(continue|redirect|close)`，redirect/close 需 reason 与 receiver_synthesis。
6. 深链：`/work link [--copy]` 生成 `kiana://work/<uid>`；打开只预选并跳到收件箱/审批中心，不算切换触发，仍需显式 `focus.use`。
7. 一端离线：不续租约，daemon 到期回收；另一端保持只读直到显式接管。离线期间不排队、不重放写命令（R12/R82）。
8. 双开：两端可同时打开同一 Work；`view_pin` 仅本地（03 D8 三件：面板在前台、滚动位置、折叠状态），不上行、不等于 focus。写操作仍按 revision/epoch CAS，冲突只显示 `E_CONFLICT{current}`。

## 10 与其他模块的接口

| 模块 | 提供给 TUI 的 | TUI 的反向约束 |
|---|---|---|
| 02 Work 账本 | Work 身份、生命周期、revision、ClaimOwner | 只读；不缓存账本、不回写 |
| 03 会话与前台 | `ForegroundSnapshot/Delta`、focus、candidates、inbox_counts、ReturnView、InboxItem | 不重排、不另建未读、不自动切焦点 |
| 04 人的注意力 | `AttentionRequest`、DeliveryLevel、claim/ack、deadline | 不自判重要性、不用本地定时器、claim 需服务端确认 |
| 05 PM 决策 | 决策编号、理由、计划/前沿、graph_rev+hash | 展示不改写；批准绑定版本，不编辑正文 |
| 06 计划/任务图 | PlanDocument/PlanGraph、PlanRevision、graph_rev+graph_hash、审批信封 | 两表示必须同修订同 hash；批准只绑 hash，不改图 |
| 07 Worker/Sub-PM | DispatchContract、Receipt、子 Work 树（深度 1） | 默认不展示 Worker 内循环；子 Work 不进焦点列表 |
| 08 Run 运行时 | L1 终态、取消/超时、settle 事件 | 取消走 `CancellationToken`，不以 UI 超时代替 |
| 09 Agent Profile/SDK | AgentProfile、能力/工具声明、SDK 版本 | 只读；不按本端猜测能力 |
| 10 调度 | pin（≤3）、配额、Occurrence 9 态、AdmissionDecision、run_now、pause | pin ≠ focus；暂停只走 `run.pause` |
| 11 预算 | 四级配额、`MicroUsd`、剩余量、Reservation | 只读；调预算需权限与 CAS |
| 12 上下文编译 | CompileReport 元数据、裁剪原因 | 不展示被丢弃原文；展开受 R54 限制 |
| 13 事实图 | FactVersion、Confidence、UnknownReason、needs_review、失效事件 | 不把过期事实当现行；改动走复核命令 |
| 14 工作区/环境 | WorkspaceBinding、EnvironmentIdentity、revision、re-probe | 只读；合并走 23，不本地改环境 |
| 15 回执/证据 | Receipt 12 字段、EvidenceManifest、CaptureStatus、分层读取 | 不把回执当验收；不内联超大证据 |
| 16 验收 | Verdict 三态、GateOutcome、ReasonCode、Findings、TTL | 不显示“完成”除非 L4 Accepted；不绕过 gate |
| 17 记忆 | 记忆候选、来源、适用范围、敏感度 | 接受/拒绝需确认；不自动写入 |
| 18 信任边界 | egress/trust 决策、脱敏、FullAccess 策略 | 不绕过；view raw 记审计 |
| 19 审批 | ApprovalStatus 9 态、ApprovalBinding、decision_seq、TTL | 只在卡/中心决策；不批量允许；通知不能批准 |
| 20 恢复 | RecoveryProposal 9 动作、DeadLetter、Unknown 对账 | 只在恢复卡执行；不自动重放 |
| 21 审计 | AuditEvent、回放引用、导出 | 只读；不编辑、不删 |
| 23 变更集成 | merge/split、workspace revision、冲突 | 展示冲突；不本地 merge |
| 24 身份 | client 注册、短期 token、principal/tenant、WorkHeaderV2 | 不从 body/query 取 principal；无凭据只读 |
| 25 数据生命周期 | MemoryEntryV2/TombstoneV2/DeletionReport、保留期 | 删除需确认；不撤销 Tombstone |
| 26 模型能力 | 模型能力/降级、LowerModelClass | 只读；不在 UI 重选模型替代调度降级 |
| 27 通知 | 投递计划、升级、脱敏、投影级别、AckKind | 失败不阻塞 Work；不把 Seen/Dismissed 当对象状态 |
| 28 组合 | PortfolioSnapshot、per-principal pin、as_of_seq | 聚合不是授权；pin 不改变 focus |
| 29 连接器 | 安装/重认证/断开/吊销/重试/审计导出 | 只在连接器页操作；不缓存凭据 |
| 31 Desktop | 共享 view model/协议、对等 fixture | 不各写一套语义；差异须命中 §9.1 代码 |

**接口测试。** 每个模块至少一个契约 fixture（JSON）由 TUI 快照消费；模块升级时先更新 fixture，再改渲染。03/19/27 的契约 fixture 是 P0，因为它们决定“用户能不能安全地做决定”。

## 11 Kiana 现状差距与分阶段落地

### 11.1 现状差距（均按本机代码核对）

| 编号 | 差距 | 证据 |
|---|---|---|
| G1 | TUI 只有一次性文本桥接，没有 Workbench 面板/订阅 | `interactive_mode/commands/panels.rs:12-32` 特判 `/work`，`:54-68` 调 `execute_headless` 输出文本；`panel_commands.rs:81-111` 的 `tui:false` 只影响 PANEL_COMMANDS 表格与补全 |
| G2 | Work RPC 只有 6 个审批/验收方法，缺 list/create/use/status/runs/submit/close/fork，也没有快照/订阅 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516`；`RpcCommandType` 33 个变体见 `rpc_types.rs:84`；`get_commands` 在 `rpc_mode.rs:1937` 未收录 Work 方法 |
| G3 | 没有 03 前台快照/增量协议；现有事件流是通用 `WireEvent` | `event_feed.rs:234`（`WireEvent {seq, channel, type, data}`）；`DEFAULT_QUEUE_CAPACITY=4096`（:44）、`DEFAULT_DURABLE_CAPACITY=4096`（:46）、`MAX_AHEAD=1024`（:48）、`HEARTBEAT_INTERVAL_SECS=15`（:50）；publish 在 :356，stringify 在 :374/:433；无 `ForegroundSnapshot` |
| G4 | 没有收件箱/未读模型；03 的 `InboxItem` 未落地 | 全仓无 inbox 类型；`kiana.inbox` 是用户输入队列，不是注意力收件箱 |
| G5 | 没有 `app.work.*` 键位，Workbench 快捷键未注册 | `crates/kiana-tui/src/keybindings.rs:68` 47 个 id；`crates/kiana-config/src/keybindings/mod.rs:234-406` 的 `app_keybindings_for` 无 work 项 |
| G6 | 没有 Workbench view model 与多面板布局；渲染只覆盖 `pending_user` | `code-tui-host.md` 的渲染事实；`main_screen.rs` 单主区，`alt_screen.rs` 只服务选择器/预览 |
| G7 | 存在“裸 finish”旁路，直接把 Submitted 翻成 Accepted/Rejected | `crates/kiana-session/src/agent_session/work_api.rs:115-141`；TUI 桥接 `/work reject` 在 `interactive_mode/commands/panels.rs:12-32/54-68` 调到 `panel_commands.rs:284` 的 `finish_work_verification`；另见 `rpc_mode.rs:333/1501`（M18） |
| G8 | 终端通知只有 OSC 9 / OSC 7501 根记录，无 OSC 777、无审批通知语义 | `crates/kiana-tui/src/terminal.rs:347`；`program_status.rs:1-45`（`state[:app][:kind][:msg]`，msg 2048 字节） |
| G9 | 无 focus lease、无 client 注册、无多端冲突处理 | 24 的 client 模型尚未接入 TUI；`event_feed` 只有 bearer 级鉴权 |
| G10 | 无 `kiana-json` 的 Workbench 协议类型与 fixture | 现有 Work 结构在 `kiana-session` 内部；共享类型应落 `kiana-session-core/src/work_protocol.rs`（`kiana-interactive` 与 `kiana-rpc-print` 都已依赖），不以 `kiana-rpc-print` 承载 |
| G11 | 端侧共享读模型缺失：ReturnView/InboxItem/CompileReport/FactVersion/PortfolioSnapshot/HandoffPacket 与 Receipt/EvidenceManifest/GateOutcome/AcceptanceKey 均无落地类型 | 全仓检索无对应结构；现有仅 `WorkVerdict`/`WorkAcceptanceDecision`（`subagent/verify.rs:88`）、`WorkEvidence`（`subagent/work.rs:379`） |

### 11.2 分阶段落地

每一阶段都必须能独立验收：有真实入口、有快照测试、有可回滚的 feature 开关；不把“所有面板都做完”当成一个里程碑。

**后端读模型前置矩阵。** 阶段能否验收只取决于下表“仓库现状”；标 blocked 的行不得用 mock 验收。

| 对象/命令 | 所属模块 | 仓库现状 | 交付阶段 |
|---|---|---|---|
| ForegroundSnapshot/Delta、FocusResolution | 03 | 缺失（G3/G11） | S1 最小投影 |
| WorkHeaderV2/ClaimOwner | 02/24 | 部分：WorkHeader 无 identity/claim | S1 |
| ReturnView/InboxItem | 03 | 缺失（G4/G11） | S1 投影，S2 UI |
| AttentionRequest/claim/response | 04 | 仅设计，未落地 | S1 协议，S3 卡 |
| ApprovalBinding/decision_seq/9 态 | 19 | 4 态、无 decision_seq、first-wins（`approval_broker.rs:115-133/218`） | S3 前置；未补齐则降级 |
| PlanDocument/PlanGraph | 06 | 仅设计 | S2 读模型（blocked） |
| Receipt/EvidenceManifest/CaptureStatus | 15 | 仅 WorkEvidence（`work.rs:379`） | S1 投影，S4 UI |
| Verdict/GateOutcome/AcceptanceKey/ReasonCode | 16 | 仅 WorkVerdict/WorkAcceptanceDecision（`verify.rs:88`） | S1 投影，S4 UI |
| SchedulerView/Occurrence/AdmissionDecision | 10 | 仅设计 | S6 只读（blocked） |
| CompileReport/FactVersion/PortfolioSnapshot | 12/13/28 | 缺失 | S5 blocked，不得 mock 验收 |
| HandoffPacket | 04 | 缺失 | S4 UI，读模型未合入前 blocked（§7 D3A 同） |
| 预算四级配额/MicroUsd | 11 | 仅通用 BudgetSnapshot（`budget.rs:265`） | S5 缩减为现有字段 |
| RecoveryProposal/DeadLetter、MemoryEntryV2/TombstoneV2 | 20/17/25 | 仅设计/部分（kiana-memory） | S6/S5 只读 |

**S1 协议与只读快照（P0）。**

- 前置（G11）：15/16 的最小读模型投影（Receipt/EvidenceManifest/CaptureStatus、Verdict/GateOutcome/AcceptanceKey/ReasonCode）先落共享 crate；没有投影时 S1 只覆盖 Work 头与焦点，不宣称“四层状态可验收”。
- 数据源：TUI 是进程内直连 AgentSession（`interactive_mode.rs:1997`，`main.rs:75-79` 的 LocalSet），不是 daemon 客户端。新增 `ForegroundSource` trait 与 `LocalForegroundSource`，在 `kiana-interactive` 的 LocalSet 上从 AgentSession/WorkStore 投影出共享快照/增量类型，同进程用 tokio broadcast/mpsc，取消用 `CancellationToken`；断连/重连语义只对跨进程客户端（JSONL）生效。
- 交付：`ForegroundSnapshot/Delta` 的 Rust 类型与 kiana-json 编码；LocalForegroundSource；常驻 Work 头（四层状态、焦点、收件箱计数）；把 `/work status` 的一次性文本桥接升级为同一 view model 的一次性输出。
- 位置：`crates/kiana-session-core/src/work_protocol.rs`（新增；该 crate 已有 kiana-json，且 `kiana-interactive`、`kiana-rpc-print` 都依赖）；`crates/kiana-interactive/src/workbench/`（新增）。`kiana-rpc-print` 只保留 JSONL envelope/传输。
- 验收：用真实 AgentSession/DurableWorkStore 录制快照（不要求 daemon）；`cargo nextest run -p kiana-session-core -p kiana-interactive` 的序列化 golden 与 insta 快照通过；`cargo nextest run -p kiana-rpc-print` 只验 JSONL envelope；注入 source 验证未知 kind 不崩溃、跨进程断连水位与重取。
- 独立开关：`workbench.readonly = true`；关闭时不改变现有 TUI 行为。

**S2 工作台 IA、收件箱与 ReturnView（P0）。**

- 前置：S1 的 ReturnView/InboxItem 投影；06 的 PlanDocument/PlanGraph 未落地前，计划卡只显示“未接入 · 阶段 · 文档链接”（M28），不渲染假 diff。
- 交付：`F2` 工作台、`F4` 收件箱、ReturnView 三选一（续跑/查看全部/忽略）、80/60 列降级布局；收件箱 `read` 与 `ack` 分开。
- 位置：`kiana-interactive/src/workbench/{layout,inbox,return_view}.rs`；键位注册到 `kiana-config/src/keybindings/mod.rs` 的新 `app.work.*` 段（不覆盖现有 id）。
- 验收：insta 快照覆盖 120×40 / 80×24 / 60×20 / 40×15；ReturnView 字段与 03 fixture 一致；未读只由 Seen 清除，Dismissed 不影响未读；`Esc` 优先级测试通过。

**S3 审批卡与审批中心（P0）。**

- 前置：19 补齐 `decision_seq`/9 态/`ApprovalBinding`（矩阵行）。补齐前 S3 只验收现有 4 态的 `expires_at_ms` 倒计时、first-wins 折叠与 `ApprovedPendingExecution` 展示，不做 decision_seq/Conflict/九态测试。
- 交付（补齐后）：卡片字段、decision_seq CAS、Conflict 显示、批量拒绝（仅 Reject，限当前页）、审批中心排序；`a/A/d/v/e/w/R/f` 只在卡片聚焦时生效；暂停走 `run.pause`，不进 decision。
- 位置：`kiana-interactive/src/workbench/approval.rs`；对接 19 的 ApprovalView（`approval_broker.rs:145`）。
- 验收：假时钟测试 50%/80%/100% 提醒；19 补齐后两端并发决策只产生一个赢家；`ApprovedPendingExecution` 不显示“已执行”；断开后重连的过期审批不可批准。

**S4 回执、证据、事实与验收（P0）。**

- 前置：S1 的 15/16 投影。仅现有 `WorkVerdict`/`WorkAcceptanceDecision` 时，S4 只做只读卡（`verify.rs:88`、`work.rs:379` 的 WorkEvidence）；Receipt 12 字段/EvidenceManifest/CaptureStatus/GateOutcome/AcceptanceKey 属投影后才能验收。
- 交付：Receipt 卡、Evidence 分层展开、Fact 版本与 needs_review、Verdict/GateOutcome 卡；不提供裸 `/work accept`；Unverified 固定文案。
- 交付（G7 改道）：删除 `panel_commands.rs:284` 的 `/work reject` → `finish_work_verification(work_id,false)` 分支，改为经 `verify_work` 或受审计的 `reject_work`；`finish_work_verification` 收窄为 crate-private/测试限定；加 TUI 回归测试断言 `/work reject` 不调用裸旁路。
- 位置：`kiana-interactive/src/workbench/{receipt,evidence,fact,acceptance}.rs`；数据来自 S1 投影，不把 `WorkHeader`（`work_store.rs:980`）当 receipt。
- 验收：Partial 回执永远不会渲染成“完成”；证据读取层级与字节上限符合 R67；`/work reject` 不触达裸 finish（G7 回归测试）。

**S5 预算、Compile、Sub-PM、handoff、记忆与组合（P1）。**

- 前置：矩阵中标 blocked 的 CompileReport/FactVersion/PortfolioSnapshot/HandoffPacket 未落地前不排期；本阶段先做能由现有数据支撑的部分。
- 交付：`/work budget` 只读（现有通用 `BudgetSnapshot`，`budget.rs:265`；四级配额待 11 投影）、`/work subpm`、`/work memory` 只读（kiana-memory）；Compile/Fact/Portfolio/Handoff 入口显示“未接入 · 阶段 · 文档链接”（M28）。
- 验收：预算耗尽显示 `Cancelled + Partial` 而不是 `Failed`（R27）；Sub-PM 树不超过 1 层且超限分页；记忆候选接受需确认；pin 与 focus 分离；blocked 项不得伪造数据。

**S6 多端 lease、无障碍、窄屏与通知（P1）。**

- 交付：`client_id` 注册、`focus.use` 接管、只读横幅、冲突 UI；`KIANA_A11Y` 线性模式；OSC 9 开关、OSC 777/52 关闭；i18n catalog；40×15 纯文本模式；10/20 读模型落地后再加调度/恢复只读面板（否则 M28）。
- 验收：两端并发交接/断线回收测试；屏幕阅读器顺序快照；`NO_COLOR`/无色主题对比检查；tmux/SSH 伪终端矩阵；sanitizer 属性测试。

**阶段依赖。** S1 是所有阶段的前置；S2/S3 可并行；S4 依赖 S1 的 15/16 投影；S5 依赖 S4 且受矩阵 blocked 行约束；S6 横切，可在 S2 后开始。每阶段结束时更新 §9.1 对等表与 §12 指标，并在矩阵中更新对应行状态；不允许“功能完成但未对等”。

## 12 验证与评测

### 12.1 产品指标（真实入口，不看测试总数）

本表与 §12.3 是 30/31 的唯一评测口径；31 §12.1 只引用不复制，指标定义与脚本放共享 eval 模块（22）。

| 指标 | 定义 | 目标 | 采集方式 |
|---|---|---|---|
| 60 秒正确选择率 | 回到终端后 60 秒内在 ReturnView 选对 continue/redirect/close 的比例；正确性按预标注 ground truth | ≥85%，n=12 | 共享评测脚本（22），两端同脚本 |
| 误批率 | 同一脚本化审批集（20 个风险审批、同一 ground truth）中错误 Allow 的比例；不可逆单列 | 不可逆 0；发布门总体 ≤2%（S2–S4 过渡 ≤5%，与桌面端发布门统一） | 共享审批脚本 + 审计 |
| 误读完成率 | 把 Partial/Unverified 当成“完成”的受试比例 | <5% | 任务后问卷 + 复述测试 |
| 打断次数 | 每客户端每小时 Active+Immediate 呈递次数（本地节流默认值，不是平台预算） | ≤6 | 客户端匿名计数（仅本地/测试） |
| ReturnView 首屏 | 回到终端到三选一可操作的时间；TUI 进程内 p95 ≤300ms，桌面 WebView p95 ≤1s（理由：WebView 启动/恢复成本） | 分端如上 | 终端/WebView 埋点 |
| 断连恢复 | 跨进程客户端断连到可继续操作的时间；进程内不适用 | ≤5s | 断连注入测试 |
| 审批完成时间 | 固定任务：对含 3 处改动的文件完成一次写文件审批；二次确认另计；中位数 | ≤20s，n≥8 | 可用性测试 |
| 降级可用率 | 40×15 与 60×20 下完成审批/验收任务的成功率 | 100% / ≥95% | 终端尺寸矩阵 |

**R 规则 → UI 表面 → 验收用例**（只列本模块强依赖或曾误引的规则；编号与语义以 `ui-contract.md` §3 原文为准，不得把编号当表面名）：

| 规则 | UI 表面 | 验收用例 |
|---|---|---|
| R2 | 验收卡只出现提交/重验/接受未验证/关闭/对账 | 客户端命令集不含 Accept/Reject；FakeGate 测试 |
| R8 | 所有写操作走服务端命令与 CAS | 本地不产生 Accepted/Rejected；断连只读 |
| R25 | 交付物行的 lease 与心跳 | 10min/60s 展示；不用于焦点/审批/验收 |
| R26 | ProgressBoard 列表与分页 | list 分页不回退到 R26 之外的语义 |
| R42 | Work 头的调度徽标与 pause 原因 | header 快照含 scheduling.pause；暂停后徽标可见 |
| R44–R49 | 预算面板与 BudgetBlocked 四动作 | 最紧祖先、0.5/0.8 告警、15% 预留、reservation TTL 120s |
| R48 | 预算 degradation 0–6（与终端能力 L0–L6 分开） | 预算降级不改变终端能力徽标 |
| R58 | FactCandidate 隔离区与 FactGrant 列表 | 候选不静默注入；grant 可见可撤销 |
| R72 | 验收 TTL 倒计时（7d/24h/72h） | 超时进入 NeedsManualReconciliation |
| R82 | 恢复卡九动作 | 每动作映射 §2.6；互斥与过期拒绝 |
| R94 | 外部渠道只开通知，审批必须在审批中心决策 | 通知内决策按钮不存在；跳转预选测试 |
| R95 | 进度合并 30s/5min、上限 20；非进度不合并 | 合并快照断言；审批/失败类逐条呈现 |
| R96 | Portfolio pin 徽标 | pin 不改变 focus；解除 pin 不切换焦点 |
| R99 | 全部协议 JSON 走 `kiana-json`，seq/watermark 单调 | fixture 键序/数字格式断言 |
| R102 | 面板数据源版本与只读降级 | 版本不匹配进入只读并提示升级 |

### 12.2 自动化

- **insta 快照**：`WorkbenchViewModel` × 状态矩阵（无 Work/未启用/无权限/离线/过滤空；冲突/过期/Unknown/Partial/Unverified）× 尺寸矩阵（40×15、60×20、80×24、120×40、200×50）。快照文件提交，`.snap.new` 必须审阅。
- **协议回放**：录制真实 `ForegroundSnapshot/Delta` 与命令响应，按 `seq` 重放；断言 TUI 不重排、不丢事件、gap 触发全量。未知 kind 的向前兼容用注入测试。
- **ReturnView 契约**：fixture 键集合恰为 `work/objective/acceptance/last_decision/unseen_receipts/stale_facts/generated_at_ms`，四段为列表（回执/未完成义务/环境差异/未决事实）；断言零 count、零摘要、零 model token（不出现 `unread_count/receipt_count/stale_count/budget_delta/since_you_left`），数量只能由客户端对收到的列表 `len()`。
- **并发/时钟**：假时钟验证 TTL 50/80/100%；19 补齐 `decision_seq` 后两端同时 `ApprovalDecide` 只产生一个赢家（补齐前只验 first-wins）；lease 回收与 epoch 冲突。
- **渲染安全**：sanitizer 属性测试（任意字节序列不产生 OSC/DCS/CSI 输出）；通知标题/正文长度与脱敏快照；OSC 9 完整字节断言。
- **性能**：用现有 Criterion-free bench（`cargo bench --bench alt_screen_bench` / `render_churn_bench`）测首屏与 120×40 帧耗时；长列表 10k 条滚动；证据分页内存峰值。不新增 criterion/divan，除非先在 `ARCHITECTURE.md` 附录 A 登记。
- **无障碍**：线性模式输出快照；朗读行断言；无色主题对比度检查；屏幕阅读器手工验收（NVDA/Orca 至少各一次）。
- **Desktop 对等**：模块 31 用 Playwright/WebDriver 驱动 Tauri 窗口，读取同一 fixture；对比两端对象状态词与可用操作集合。协议回放器两端共用。
- **真实入口冒烟**：启动 `kiana` TUI → `/work create` → 收到审批 → `a` → 看到 Receipt → 看到 Verdict；另跑 `kiana-rpc-print` 的等价命令，断言同一账本。

### 12.3 评测设计

沿用 OVERVIEW 的 A0/A1/A2/B/C 臂；30/31 共用同一臂定义、同一主指标与同一评测脚本，不再各写一套：

- A0：纯聊天（无 Work 对象）——基线。
- A1：只读 Workbench（S1/S2）——验证“看见对象”是否已改善恢复决策。
- A2：完整 Workbench（S1–S4）——验证审批/回执/验收分层。
- B：A2 + 多端与 handoff。
- C：A2 + 无障碍/窄屏。

主指标是**独立验收率、误判完成率、全链路 token 与耗时**，不是界面信息量；若 A1/A2 只在“看起来更丰富”上提升而验收率无变化，则按 Agentless 的反证处理：削减面板，而不是继续加。

## 13 未解决风险

| 编号 | 风险 | 影响 | 当前缓解 | 触发信号 |
|---|---|---|---|---|
| X1 | 窄终端/SSH 下审批信息被截断，用户在未看全绑定时允许 | 不可逆副作用、误批 | 最小模式逐字段确认；`a` 前强制 `v`；审批中心不显示完整命令；S6 伪终端矩阵 | 误批率 >2% 或最小模式任务失败 |
| X2 | 多端同时决策/交接，CAS 与 lease 的边界在真实网络下出现竞态 | 重复执行、验收被覆盖 | 服务端 CAS + epoch + 冲突 UI；不本地重放；S6 并发测试 | 出现两个“已接受”或审批执行两次 |
| X3 | 四层语义仍被 UI 压缩（状态带截断、卡片标题过短）导致“完成”误读 | 用户提前关闭 Work、漏验收 | 固定词汇与符号；Unverified 永不省略；误读率测试；文案评审 | 复述测试误读率 >5% |
| X4 | WP21 协议未最终定稿，事件名/字段可能变化 | 返工、两端不一致 | 以 03 快照为唯一入口；`schema_version` + 未知 kind 忽略；契约 fixture 先行 | 协议改动导致 30/31 同时改字段 |
| X5 | `work_api.rs` 的裸 finish 旁路仍可能被 CLI/RPC 调用；当前 TUI `/work reject` 就走该旁路 | 账本出现未经 gate 的 Accepted | S4 删除/改道 `panel_commands.rs:284` 分支并加回归测试；推动 M18 在服务端收紧 | 账本出现无 `Verdict` 的 Accepted |
| X6 | alt screen 与 scrollback/无障碍冲突，工作台退出后历史错位 | 复制/回读困难、屏幕阅读器混乱 | 默认内联；工作台显式；不重排已提交行；线性模式禁用 alt screen | 用户报告“历史乱了” |
| X7 | 通知噪音、OSC 兼容性与注入 | 打扰、终端异常、信息泄露 | 默认聚合与关闭 OSC 777/52；统一 sanitizer；固定模板；失败不阻塞 | 通知投诉、异常转义序列 |
| X8 | 性能不达标（CJK 宽字符、大证据、长列表） | 卡顿、内存峰值 | 分层读取、窗口化、33ms 合并、预算门禁 | p95 帧耗时 >16ms 或内存 >30MB |
| X9 | Work 结构本身收益不足（Agentless 反证） | 复杂 UI 只是装饰 | 第 12 节以验收率/成本为主指标；A0/A1/A2 对照；可裁剪面板 | A1/A2 相对 A0 无显著验收率提升 |
| X10 | Desktop 尚未实现（无 `desktop/`），对等表停留在纸面 | 跨端承诺落空 | 30/31 共用 fixture；31 落地前对等表标“未实现” | 31 延期超过一个阶段 |

**最大的三个风险**：X1（窄终端审批截断）、X2（多端决策/交接竞态）、X3（四层语义被误读为完成）。三者的共同点是“界面看起来正常，但用户做了错误的决定”，因此都必须用真实任务测试而不是快照漂亮程度来验收。

## 14 参考文献

标注规则：**[已核实]** 表示本次会话实际打开文件或已在模块 04/OVERVIEW 中逐项核对；**[修正]** 表示按审计更正后引用；**[搜索片段]** 表示仅见摘要/片段，未逐字核对；**[未核实]** 表示按公开常识使用但不作为硬依据。审计中 `exists=false` 或 `claim_status=wrong` 的条目未列入。

### 14.1 契约、审计与工作设计

1. `/tmp/kplan/wf-ui/ui-contract.md`：§1 对象与四层、§2 操作、§3 R1–R102、§4 03 前台协议 / envelope / 通道能力、§5 M1–M30。[已核实]
2. `/tmp/kplan/work-design/00-OVERVIEW.md`：模块地图、INV-01..22、WP-D0..D6、A0/A1/A2/B/C、论文核对表。[已核实]
3. `/tmp/kplan/wf-ui/audit-tui.md`：N-1..N-8、K-1..K-10、A-1..A-9、I-1..I-7、M-1..M-9、§4 参考实现路径。[已核实]
4. `/tmp/kplan/wf-ui/audit-protocol.md`：20 项替换、空态/错误/重连/能力协商/分页要求、§4 路径。[已核实]
5. `/tmp/kplan/wf-ui/audit-work.md`：run tree → Receipt/Verdict/Approval、§4 路径、NATIVE_CHILD_RECOVERY 等。[已核实]
6. `/tmp/kplan/wf-ui/code-tui-host.md`：kiana-tui 70k 行、kiana-interactive 83k 行、渲染循环、`panel_commands.rs`、`rpc_mode.rs`、`event_feed.rs`、`work_api.rs` 等现状。[已核实]
7. `/tmp/kplan/work-design/modules/03-conversation-focus.md`：D5 ReturnView 排序、D6 显式 `/work use`、D7 回执/证据一等对象。[已核实]
8. `/tmp/kplan/work-design/modules/04-human-attention.md`：注意力对象、DeliveryLevel、claim、Horvitz/Mark/Bansal/Fitz/Nanji 的核对与修正。[已核实]
9. `/tmp/kplan/work-design/modules/19-approval-center.md`：D6 状态机/CAS、D7 TTL、ApprovalBinding。[已核实]
10. `/tmp/kplan/work-design/modules/24-identity-continuity.md`：D7 client 注册、短期 token。[已核实]
11. `/tmp/kplan/work-design/modules/27-notification-delivery.md`：D6 升级表、TUI 标题/正文限制、脱敏、Seen/Dismissed。[已核实]
12. `/tmp/kplan/work-design/modules/28-work-portfolio.md`：D11 PortfolioSnapshot、pin 与 focus 分离。[已核实]
13. `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`：第 7/16/17/19/51 行原话。[已核实]

### 14.2 本机代码（本次打开）

14. `crates/kiana-session/src/panel_commands.rs:81-111`：`PANEL_COMMANDS`、`work tui:false`、`WORK_COMMAND_USAGE`。[已核实]
15. `crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516`（work 审批/验收 RPC）、`:1937`（`get_commands`）；`rpc_types.rs:84`（33 变体）。[已核实]
16. `crates/kiana-rpc-print/src/event_feed.rs:234`（`WireEvent`）、`DEFAULT_QUEUE_CAPACITY=4096`（:44）、`DEFAULT_DURABLE_CAPACITY=4096`（:46）、`MAX_AHEAD=1024`（:48）、`HEARTBEAT_INTERVAL_SECS=15`（:50）、`publish` :356 与 `:374`/`:433` 的 kiana-json 序列化。[已核实]
17. `crates/kiana-session/src/agent_session/work_api.rs:115-141`：`finish_work_verification` 裸旁路；调用点 `rpc_mode.rs:333/1501`、`panel_commands.rs:284`。[已核实]
18. `crates/kiana-session/src/subagent/work_store.rs:895-930`：`WorkLifecycle` 10 状态；`:980` `WorkHeader`。[已核实]
19. `crates/kiana-tui/src/keybindings.rs:68`（47 个 `tui.*` id，不含 `app.*`）、`crates/kiana-config/src/keybindings/mod.rs:219`（`app_keybindings_for`，:234–406 注册 44 个 `app.*`）、`:234/248/251/254/267/278/281/341/346/349/350/357-362`（冲突键）；仅 `f3` 被占用。[已核实]
20. `crates/kiana-tui/src/program_status.rs:1-45`：OSC 7501 根记录、`state[:app][:kind][:msg]`、msg 2048 字节。[已核实]
21. `crates/kiana-tui/src/terminal.rs:347`（OSC 9 文本）、`:99-103`（OSC 9;4 进度）。[已核实]
22. `crates/kiana-tui/src/alt_screen.rs:127`（`\x1b[?1049h`）、`:1209`（`TuiAltScreen`）；`main_screen.rs:1368`（`compute_line_diff`）；`crates/kiana-interactive/src/chat_viewport.rs:74`（`ChatViewport`）、`:106`（`create_chat_viewport`）。[已核实]

### 14.3 参考实现（本机打开）

23. `reference_project/codex/codex-rs/tui/src/sidebar_tab_strip.rs:1-4,68-98`：选中标签可见、右侧 add 保留、绘制与命中同源。[已核实：本次打开]
24. `reference_project/codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs:317-342,562-576,760-780`：审批选择视图、全屏快捷键与命令预览。[已核实：本次打开]
25. `reference_project/codex/codex-rs/tui/src/screen_reader.rs:1-17`：宿主探测 + `DETECTION_TIMEOUT=450ms`。[已核实：本次打开]
26. `reference_project/codex/codex-rs/tui/src/transcript_reflow.rs:1-18`：resize 重排与 75ms 去抖。[已核实：本次打开]
27. `reference_project/gemini-cli/packages/cli/src/ui/layouts/ScreenReaderAppLayout.tsx:18-47`：Notifications/Footer/主区/对话框/输入 的固定顺序与 90% 宽度。[已核实：本次打开]
28. `reference_project/gemini-cli/packages/cli/src/ui/utils/pendingAttentionNotification.ts:17-45`：多来源归一为单一待注意力对象。[已核实：本次打开]
29. `reference_project/opencode/packages/tui/src/attention.ts:56-63,78-83,134-161`：清洗/截断、focus=unknown 的跳过、声音与通知分离。[已核实：本次打开]
30. `reference_project/opencode/specs/v2/event-stream-architecture.md`：Delivery Law、每连接 4096 队列、溢出只影响该连接。[已核实：本次打开]
31. `reference_project/goose/ui/desktop/src/components/ToolApprovalButtons.tsx:8-26`：allowOnce/alwaysAllow/deny/staleApprovalRequest 文案。[已核实：本次打开]
32. `reference_project/ClaudeCode/src/context/notifications.tsx:1-30`：priority/invalidates/fold/timeoutMs。[已核实：本次打开]
33. `reference_project/ClaudeCode/src/hooks/useAwaySummary.ts:75-115`：失焦延迟生成、聚焦中止。[已核实：本次打开]

### 14.4 论文与规范

34. Horvitz, *Principles of Mixed-Initiative User Interfaces*, CHI '99, pp.159-166, DOI 10.1145/302979.303030。[已核实：模块 04]
35. Mark, Gudith, Klocke, CHI '08 中断研究。**修正**：不存在“23 分钟”结论；邮件长度 Baseline 31.49 / Same 29.17 / Different 30.16，B 与 D p<.15。[修正：模块 04]
36. Bansal et al., *Does the Whole Exceed its Parts?*, CHI 2021, arXiv:2006.14779。[已核实：模块 04]
37. Nanji et al., JAMIA 2014;21(3):487-491（临床告警忽略/覆盖）。本文件不复用具体百分比。[已核实：模块 04]
38. Fitz et al., CHB 101 (2019) 84-94, DOI 10.1016/j.chb.2019.07.016。**修正**：n=237、每天 3 次、压力下降；其他结果不支持。[修正：模块 04]
39. *Why Do Multi-Agent LLM Systems Fail?* (MAST), arXiv:2503.13657：1,642 traces、7 框架、14 失败模式，44.2/32.3/23.5。[已核实：OVERVIEW]
40. *Complexity Trap*, arXiv:2508.21433。[已核实：OVERVIEW]
41. *Scaling Agent Systems*, arXiv:2512.08296 v3：260 配置、6 benchmark、R²=0.373/0.413、+80.8% 至 −70.0%。[已核实：OVERVIEW]
42. *When Retrieval Hurts*, arXiv:2605.14478：stale-only 15/17、13/17；current-only 0/17；none 1/17。样本小，置信中。[已核实：OVERVIEW]
43. *Semantic Context Handoff*, arXiv:2611.24357：80.0→86.9 Pass@1、token −43%、wall time −41%；作者自报。[已核实：OVERVIEW；置信中]
44. *TRACE*, arXiv:2609.33517：VIA 92.6–98.3%、IIR 98.4–99.5%、CUPMem 3.99× tokens。[已核实：OVERVIEW]
45. *ImpossibleBench*, arXiv:2510.20270：54%→9%。[已核实：OVERVIEW]
46. *Agentless*, arXiv:2407.01489：96/300=32.00%、$0.70。[已核实：OVERVIEW]
47. WCAG 2.2，SC 1.4.1 / 1.4.10 / 4.1.3：按公开条款号引用，未逐字核对原文。[未核实]
48. xterm 控制序列 OSC 9 / OSC 777 / OSC 52：按公开终端惯例引用，未核对具体实现文档。[未核实]
49. Tauri 2 WebDriver 测试：按公开能力描述引用，未在本机验证。[未核实]

### 14.5 未采用或需补充核对的条目

- Ghostty 对 OSC 9 正文截断为 252 字节加省略号：未核实，本文件不引用该数字。
- Codex 在 `notifications/mod.rs:58-67` 对 OSC 9 的门控：未核实，本文件只引用已打开的审批/侧栏/屏幕阅读器文件。
- “18/20 事件名未核实”：本文件不依赖具体 `notify.*` 事件名，只依赖 03 的 snapshot/delta 与 WP21 的方法族。
- Codex `approval_overlay.rs` 760-773 的精确语义：仅按打开范围引用为“命令预览与网络审批上下文”，未逐行确认分支。
- opencode `permission.tsx`、Claude Code 的 `VirtualMessageList` 等路径：本模块未直接使用，不列入正文依据。

---

**文档结束。** 本模块的决策清单：D1 默认内联、F2 工作台；D2 一条会话流 + 四层固定词汇；D3 十五类对象矩阵；D3A 契约 §1 其余对象的入口矩阵；D4 服务端 DeliveryLevel 驱动的注意力分级；D5 单焦点 + 单写者 lease + 本地 view_pin；D6 审批卡 TTL/CAS、批量只拒绝；D7 五类空态与断连恢复；D8 线性无障碍与 i18n；D9 性能预算与 scrollback 边界；D10 统一 sanitizer 与 OSC 策略；D11 能力探测、窄终端、终端能力 L0–L6 与远程会话；D12 只消费协议、kiana-json、最小本地状态。

