# WP15 Work 命令映射与交互验收记录

> **用途与状态** 本页保留用于校验控制协议方法和 Work 命令映射的历史验收矩阵，且被仓库门禁和集成测试读取。表格中的“TUI / Desktop”列沿用 2026-11 的设计分工，不能作为当前用户界面已交付的依据。当前产品入口是 Agent、Work 两种模式，桌面接入为 VS Code 集成终端。当前界面和缺口见[终端界面与 Codex 桥接](../09-terminal-ui.md)，Work 行为见[Work 与 PM 生命周期](../06-work-pm-lifecycle.md)。下方设计要求和阶段标记属于历史验收范围。

> 历史依据：2026-11 制定的 M30 Work 交互提案及其验收材料。原提案和任务计划已移出当前仓库并保存在迁移备份中，此处仅保留门禁使用的命令/协议映射和历史验收条件。
> ADR-015（Kiana Native）、ADR-016（移植结束）。Kiana 的 `文件:行号` 均为 2026-11-27 `integration-hardening` 分支核对；参考实现路径相对当时的 `reference_project/` 目录。
> 用户口头约束：“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”——不按许可过滤；许可只在核对过的行标注，未核对写“未核对”。
> 面向 codex：每个切片给“抄哪里、落到哪个文件、怎么机检”。不确定的写进开放问题，不自由发挥。

## 现行 Work 命令入口

> **最后核对** 2026-12-27，依据本机命令路由和控制协议清单。下方 WP15 矩阵保留历史验收要求。

| 终端入口 | 可用操作 |
|---|---|
| `kiana` 的 Work 标签或 `kiana work` | 打开个人工作台。当前会话若已有选中的个人工作，启动时恢复它。`kiana work desk` 也进入工作台，`kiana work --web` 打开浏览器工作台。 |
| 原生个人工作台首页 | 输入 `/help` 查看页面命令。`/work` 子命令包括 `list`、`status [编号]`、`runs <编号>`、`approvals [--all]`、`bench`、`timeline`、`memory`、`skills`、`set-budget`、`unprotect`，以及 `team`、`agenda`、`profile`、`personal`、`portfolio`、`brief`、`watch`、`unwatch`、`watches`、`unlock`、`observe`、`paired`、`plan-note`、`requirement` 和交接命令 `incoming`、`outbox`、`offer`、`receive`、`share`、`share-result`。 |
| `kiana work --classic` 或 `kiana --app work` | 分别打开个人或当前项目的 Work 会话。会话内 `/work` 默认列出工作。会话管理命令包括 `create`、`use`、`focus`、`clear`，以及 `submit`、`verify`、`rework`、`close`、`archive`、`fork`、`approve`、`deny` 管理当前会话的工作。`run-log`、`run-original`、`run-compare`、`run-annotate`、`rework-brief` 可核对运行与返工记录。输入 `/work home` 可清除个人工作的焦点。在 `kiana work` 恢复的会话中，此命令也可返回原生首页。 |

在 Work 会话输入 `/work create <目标>` 新建并选中一项工作。目标后可写多项 `--accept <验收条件>`，也可写 `--protect <路径>` 或 `--must-not <约束>`。输入 `/work fork <数字编号>` 可从现有工作创建一项分支工作。个人工作台首页请先用 `kiana work --classic` 打开会话再操作。

在系统终端用 `kiana work --help` 查看参数。主要入口如下。

| 用途 | `kiana work` 子命令 |
|---|---|
| 个人档案与团队 | `home` 查看本机档案，`pm --help` 查看账号管家的消息、设备和审批命令，`team` 查看、编辑、导入导出团队或将流程加入队列。 |
| 项目登记与进展 | `link <别名>`、`unlink <别名>`、`charter <别名>`、`portfolio [别名或委托编号]`、`report <别名>`。 |
| 项目交接 | `dispatch` 排队，`cancel` 取消，`take` 接单，`run` 按依赖批量接单，`reconcile` 核对回执，`result` 读取执行者回复，`decision` 查看或答复现场规划问题。 |
| 无人值守跑一组 Work | `auto --goal <目标> --project <目录> --max-cost <美元> --max-time <时长> --unattended` 一条命令从拆单跑到交付；不加 `--unattended` 只拆单并打印确认步骤。 |
| 持久账本 | `list` 查看工作列表，`show <编号或 UID>` 查看详情，`check <编号或 UID>` 检查记录，`audit <编号或 UID>` 导出审计材料。 |

命令参数和用例见 [CLI 参考](../user/cli.md)、[Agent 与 Work](../user/agent-and-work.md)及[团队工作台](../user/work-teams.md)。当前会话、原生首页和命令行分别由 [`panel_commands.rs`](../../../crates/kiana-session/src/panel_commands.rs)、[`work_tui/keys.rs`](../../../crates/kiana-coding-agent/src/app/work_tui/keys.rs)和 [`work_cli.rs`](../../../crates/kiana-coding-agent/src/work_cli.rs)分发。

### 回信等待（:work agenda wait）

**已交付**（#1120，最后核对 2026-12-29）：存盘按记录计算需要的最高版本并保持已有高版本；仅兼容已知 v3 错标 v4 的结构完整记录，修改前备份为 `personal-reply-waits.v3.regressed.backup.json`。其他损坏或未知版本不覆盖，普通待办仍可显示和修改，并提示回信文件位置。

**已交付**（#791，最后核对 2026-12-29）：可对等待中的同一线程用 `wait goal add <等待编号> <事项>` 添加最多 16 项，用 `wait goal done <等待编号> <事项编号>` 记录用户确认，用 `wait goal reopen <等待编号> <事项编号>` 恢复待确认。每项保留最多 64 次确认或恢复记录，达到上限时拒绝新变更并保留历史。收到回信只保留回复线索，不自动完成事项；到期合并提醒未确认项及原线程，来源不可用时说明原因。全部事项经用户确认后停止提醒；恢复某项会使旧检查失效。事项使用记录格式 v4，升级前备份 v1/v2/v3，旧版程序不能读 v4；不自动发送或执行后续任务。

**已交付**（#725，最后核对 2026-12-29）：原 `add` 保留任意回复模式；`add-human` 等待人工回复。来源消息可显式声明 `reply_kind` 为 `human`、`automatic` 或 `unknown`；缺失视为未知，不从主题和缺失字段推断。登记时说明当前来源的分类样本情况；同一消息的人工与其他分类矛盾时明确提示矛盾；该消息不能作为人工回复结案。自动回复保留线索并继续等待；未知来信提示并可用 `wait confirm <编号>` 手动结案；确认时需重新读到同一条未分类来信，若来源不可读、不完整、报错、同步未覆盖该来信或截止时间、来信消失或出现冲突分类则不结案。完整来源重新分类后保留旧线索，继续按新分类处理。人工回信或手动确认只表示有人回信，不表示事项完成。人工模式使用记录格式 v3，升级时先备份 v1/v2，旧版程序不能读 v3；历史归档保留 v3 依据。

**已交付**（#559，最后核对 2026-12-26）

**已交付**（#790，最后核对 2026-12-29）：活动文件最多 64 条，满额提示未结束数量和归档入口。`:work agenda wait archive` 预览已结束记录，`archive <编号>` 逐条归档，`history <编号>` 查看记录和答复依据；未结束的等待不能归档。归档保留当时的依据但不能再重查来源，需要重查时应先完成重查。历史编号不复用；归档最多 4096 条，满额或失败时保留原记录，可重试；若历史已写入而活动文件未更新，先重试归档，再继续处理。归档是私有文件，保留已有 v1/v2 数据及备份，旧版程序不提供归档入口。

已回复的等待可用 `wait check <编号>` 手动重查；选取见过的最早匹配来源时间，保留被替换的原依据并标明更正。来源未完整覆盖截止时间时，较晚回复的截止判断标为待核，不重复提醒。需要新版记录格式时会先将原版备份为 `personal-reply-waits.v1.backup.json`；旧版程序不能读取新版记录。

`:work agenda` 提供回信等待（数据存于私有文件 `personal-reply-waits.json`，`schema_version: 1`、`2`、`3` 或 `4`）。第一版只读本地 JSON/JSONL 线程样本，不接真实邮箱、不发送邮件、不扩大权限：

- `:work agenda wait add <账号> <线程> <回复人> <YYYY-MM-DD> <HH:MM> <时区> <来源路径> [说明]`：登记等待，输出确认账号、线程、回复人、截止时间与时区。
- `:work agenda wait change <编号> <YYYY-MM-DD> <HH:MM> <时区>`：改期；`wait cancel <编号>`：取消。改期或取消后旧触发失效。
- `:work agenda wait check [编号]`：到期核对原线程；`wait prefer notify|recheck`：来源无法确认时立即通知或稍后复查。
- 工作台开着时每 5 秒看一次有没有到截止时间的等待，到了就自动核对原线程，需要你看的在输入框上方提示 30 秒，每个等待只提示一次。没开工作台时不会核对，下次打开时补上。
- `:work agenda` 列出等待及状态。到期核对只有三种结果：有符合条件回复则安静结束并保留回查入口；来源完整覆盖到截止时间且没找到回复则只提醒一次并附原线程；授权失效、断网、分页未读完或来源未同步到截止时间则显示“暂时无法确认，最后成功检查于……”，不由收件箱未更新推断对方没回。
- 来源格式：JSON 快照 `{schema_version:1, account, thread_id, subject, synced_until, complete, error, messages:[...]}` 或 JSONL（`kind:"sync"` 与 `kind:"message"` 行）；消息按账号、线程、发件人地址和来源时间严格匹配，同名联系人、同标题其他线程、自己发的跟进都不关闭等待。

## 0.0 动态 Work 对齐补丁（2026-11-28）

下列动态 Work 范围和投影记录来自 2026-11 的历史工作计划。其条款仅作为对应回归矩阵的历史来源，不能覆盖当前实现和产品状态。

- **首期只消费单机动态 Work 语义**（命令映射表的 `portfolio` / `subpm` 行、WP15-AC12/AC15/AC33/AC35）。跨 Work Portfolio（模块 28）、多租户切换（模块 24）与外部 OAuth 连接器页（模块 29）归 D7。对应协议能力位未开启时，隐藏入口或显示明确的 `deferred` 占位，视为正常降级。`sub_pm.tree` 同样按后端能力位展示。
- **动态状态展示延续“UI 永不宣称完成”**。
  - 四层完成状态的验收层须醒目显示独立的 `SpecTestConflict`，支持下钻冻结条款与只读测试复现证据。主操作引导用户裁决（修订合约或修正测试），禁止折叠为普通失败或通过（WP15-AC02/AC09/AC10）。
  - Work 头摘要及下钻面板只读展示 `SingleAgent` / `PmWorkers` 路由态、`LocalRepair` 修复范围、`DeadlockDetected` 与 MAST 在线探针告警（WP15-AC02/AC33/AC34）。
  - `compile.report` 下钻展示 4-Zone 策略、Prompt Cache 的 cached/uncached token 用量及 Concord 过期观察抑制计数。`GoalContract` 活跃的 `must_not` 约束与最新 `IntentEdit` 变更须清晰可见（WP15-AC12/AC34）。

## v2 变更说明

> 审计结论：旧版不是“全部作废”，而是层级放错——把大量精力放在 P2 外壳，把 P0 的 Work 真相、验收、注意力、多端全部留空（审计 §5.4）。v2 不推倒工程细节，而是把它们重挂到 Work 前台上：**先让 UI 不撒谎，再让 UI 好看**。

### 删除（不再出现）

1. **`/work` 只读列表作为 Work 前端**（旧版 :68；审计 §2 行 1/26、IA-2、IA-8）。删除“面板没有报错就暗示正常”的假设：只读可以保留，但必须是 Work 前台的一部分，必须展示 Unknown / Unverified / stale / incomplete。
2. **`/work accept` 与 `/work reject` 裸旁路**（旧版依赖的 WP12/WP24 旧语义；`crates/kiana-session/src/panel_commands.rs:284`；审计 §2 行 3、§5.3-2；契约 R2/R73）；以及 `finish_work_verification` 从 UI 可直达（`crates/kiana-session/src/agent_session/work_api.rs:115-141`，G7）。删除理由：`Accepted`/`Rejected` 只能由 AcceptanceGate 写，UI 不能把“提交”当“验收”。用户否决走 `/work rework` 或受审计的 reconciliation。
3. **`/tasks` 作为 Work 组合、TodoWrite/独立 Todo 面板/Ctrl+T、子 agent 嵌套 transcript、AllowOnce/AlwaysAllow/Reject 三按钮、通知 `enabled`+OSC 9 作为通知系统、`--json` 作为多端全部**（审计 §2 行 4/5/6/7/14/15、§5.3-3..8）。分别替换为：Run/工具进程视图、06 计划 DAG、child Work 卡 + 回执 + 证据、Approval Center、27 outbox + 04 四档、snapshot + delta + lease。
4. **旧版以会话为最终状态视图的 `/status` `/cost` `/usage` `/context` 定位**（审计 §2 行 9/10/11、ST-3）。命令保留为会话指标，但删除“这些就是 Work 状态”的语义；Work 段必须来自账本、回执与验收门。

### 替换（旧假设 → 新对象 / 决策）

1. `/work` 只读列表 → Work 前台：active focus、ReturnView、Inbox、证据下钻、RepairRequired（M30 D1/D2/D3/D3A；审计 §2 行 1/26）。
2. 审批卡 → Approval Center 客户端：9 态、`decision_seq` CAS、first-decision-wins（同一 seq 先到先得，后到返回 `E_CONFLICT{current}`）、单次 token、完整可执行载荷（M30 D6；19 D6/D7/D10；审计 §2 行 6、ST-6）。
3. 会话输入队列保留，但迟到结果进入 `InboxItem`，不抢焦点（M30 D4；审计 §2 行 13、§5.2-7）。
4. `/agents` → 派工准入 / Worker 容量 / permission ceiling 视图；数据未落地时显式“未接入”（M30 D3A；审计 §2 行 12）。
5. statusLine → 会话条目保留 + Work 真值（Submitted / Accepted / Unverified / 预算 / 未知），绝不显示模型自述的 done（审计 §2 行 8/25、§5.2-6；27 D3）。
6. 通知 → 27 outbox + 04 四档投递 + per-principal ack；OSC 9 只是投递通道之一（27 D1/D2/D9；审计 §2 行 7/23）。
7. 旧版 20 条 AC 与 S1–S13 工程项：**全部保留**为“工程层”（下文 AC19–AC32），但增加“外壳不得覆盖 Work 真值”的兼容断言。

### 新增

1. **S1–S6 六阶段**（M30 §11.2）：S1 协议与只读快照；S2 工作台 IA / 收件箱 / ReturnView；S3 审批卡与审批中心；S4 回执 / 证据 / 事实 / 验收；S5 预算 / Compile / Sub-PM / handoff / 记忆 / 组合；S6 多端 lease / 无障碍 / 窄屏 / 通知。
2. **AC01–AC18 + AC33–AC36 覆盖 Work 前端**：四层完成语义、五类空态、结构化错误、断线重连恢复、focus lease、收件箱与注意力分级、审批 9 态、回执与证据、验收门、预算、Compile/Sub-PM/handoff/记忆/portfolio、键位冲突、a11y/i18n、窄屏、性能、渲染安全、跨端对等；AC33–AC36 补齐对象 × 阶段矩阵（M30 P01–P18、M31 P01–P19）、PM 决策/计划/合同、治理对象未接入登记、记忆候选与 ReturnView 四段。
3. **共享线格式**落 `crates/kiana-session-core/src/work_protocol.rs`（G10；M30 §8.4）；TUI 走 `ForegroundSource` + `LocalForegroundSource`，在 LocalSet 上用 tokio broadcast/mpsc，取消用 `CancellationToken`（M30 §8.5）。
4. **明确的跨计划依赖**：WP21（协议）→ WP15/WP22 → WP23 → WP24；WP21 未落地时只用进程内投影与录制 fixture，不声称跨进程能力。
5. **阻断矩阵验收纪律**：M30 §11.2 中标 blocked 的对象不得用 mock 验收，只能显示“未接入 · 阶段 · 文档链接”（M30 §11.2）。
6. **编号对照与上游订正**：M30 S1–S6、M31 S1–S7、WP22 S0–S10、WP23 S1–S16、WP24 S1–S13、WP15 S1–S6 六套阶段编号在 AC33 统一对照；WP24 AC52 的 `S2-S6` 实际指模块 30 的 S2–S6，不是 WP24 自己的切片（本计划不能改 WP24，已登记为上游订正）。

## 目标与范围（含明确不做的内容）

### 一句话目标

把 TUI 从“命令列表 + 一次性文本”升级为 **Work 前台**：每个会话一个 active focus；回到终端先看到 ReturnView（等待我的 / 未完成义务 / 最近回执 / 过期事实）；每个结论可下钻到回执、证据、适用 revision 与验收裁决；所有完成状态只来自账本、验收门与回执，**UI 永不宣称完成**。命令 / 输入 / 渲染工程项保留为外壳层。

### 做（In scope）

1. **S1 协议与只读快照**：`ForegroundSnapshot` / `ForegroundDelta`（5 种事件）、envelope、watermark、resync 阈值从 `limits` 读、未知 kind 向前兼容；`ForegroundSource` trait 与 `LocalForegroundSource`；常驻 Work 头（四层状态、focus、收件箱计数）；`/work status` 从一次性文本升级为同一 view model。
2. **S2 工作台 IA、收件箱、ReturnView**：F2 alt-screen 工作台、F4 收件箱、ReturnView 三选一（续跑 / 查看全部 / 忽略，忽略仅本地）、80/60 列折叠布局、收件箱 `read` 与 `ack` 分离。
3. **S3 审批卡与审批中心**：9 态、`decision_seq` CAS、first-decision-wins、单次 token、TTL 1–60 分钟（默认 10）、批量仅 Reject（限当前页）、自动复核撤回走独立 `Invalidated` 事件（不是并发 CAS）；问题卡 1–3 问 × 2–4 选项 + `default_action`；`a/A/d/v/e/w/R/f` 仅在卡片聚焦时生效。
4. **S4 回执、证据、事实与验收**：Receipt 12 字段、三态陈述、Partial 不显示完成；证据分层 4096 / 65536 / 32KiB；FactVersion Current / Historical / Unknown；Verdict 三态 + GateOutcome 五态；删除 `/work reject` 裸旁路，新增 `/work rework`；Unverified 固定文案。
5. **S5 预算、Compile、Sub-PM、handoff、记忆与组合**：整数 microdollars、最紧祖先、15% 验证预留、降级 0–6、BudgetBlocked 四动作；CompileReport 仅元数据；Sub-PM 深度 1；HandoffPacket 固定 schema；记忆候选需确认；pin ≠ focus；portfolio watermark / incomplete。
6. **S6 多端 lease、无障碍、窄屏、通知**：`client_id`、`focus.use` 接管、只读横幅、冲突 UI；`KIANA_A11Y` 线性模式；NO_COLOR / 色盲；i18n；40×15 纯文本；OSC 9 开关与 OSC 777/52 关闭；sanitizer。
7. **工程层 W1–W11**（保留旧版合格项）：命令元数据单一真源与两页 `/help`；headless 四类策略；`/status` `/cost` `/usage` `/context`；`/doctor --json`；`/autocompact`；`/init` `/review`；只读面板；队列批量出队与附件还原；粘贴折叠配置 + `paste_store`；图片附件；diff；`/theme`；statusLine / terminalTitle；键位冲突修复。

### 默认值必须保持现状（兼容性硬约束）

| 命名空间 / 开关 | 默认值 | 为什么 |
|---|---|---|
| `ui.paste` | `{enabled:true, maxLines:10, maxChars:1000}` | 与现有硬编码一致（`crates/kiana-tui/src/components/editor/mod.rs:2528`），现有编辑器快照不得改 |
| `diff` | `{syntaxHighlight:false, wordLevel:false, contextLines:3, showLineNumbers:true}` | 默认输出必须与 `render_diff` 现状逐字节相同（`crates/kiana-ui-kit/tests/diff.rs` 不改） |
| `statusLine` | `{type:"none", items:[], command:null, timeoutMs:5000, refreshIntervalMs:2000}` | footer 现状不出现状态栏；只有显式配置才显示 |
| `terminalTitle` | `{enabled:true, template:"{app} - {model} - {cwd}"}` | 与 `update_terminal_title` 现状字符串等价（`crates/kiana-interactive/src/interactive_mode.rs:3802`） |
| `workbench.enabled` | `false` | Work 前台总开关；关闭时 `/work` 回退现有只读文本路径，旧界面逐字节不变；S1/S2 合入后仍默认关闭，S3 后按环境灰度开启（M30 §11.2 只要求“独立开关”，`enabled` 为本计划新增并登记 WP01） |
| `workbench.readonly` | `false` | 仅在 `workbench.enabled=true` 时生效：`true` 为只读投影（S1/S2 阶段验收），`false` 才允许写命令（S3+）；`enabled=false` 时忽略本键 |

两键关系与迁移：`enabled=false` → 旧行为（`readonly` 被忽略）；`enabled=true & readonly=true` → 只读工作台；`enabled=true & readonly=false` → 可写工作台。两键都必须登记进 WP01 settings schema；旧配置缺键按 `false` 读取，不做一次性迁移写回（缺 `enabled` 不因存在 `readonly=true` 而自动启用）。新增 Work 配置只增不改；键名最终以 WP01 合并层为准，本计划只认“默认关闭 / 默认等价现状”。写盘 JSON 一律走 `kiana-json`，键序与数字格式稳定。

### 明确不做（Out of scope）

| 不做 | 理由 / 归属 |
|---|---|
| Desktop / WebView 实现、Tauri 壳 | WP22（模块 31）；本计划只保证共享线格式与对等 fixture，不写桌面代码 |
| 协议服务端、账本、v3 方法实现 | WP21；本计划只消费，不自造 |
| 同机多客户端 lease / 接管的服务端语义 | WP23；本计划 S6 只做客户端表现与 fake 第二客户端测试 |
| Work v1 只读消费端 | WP24；必须在 WP15/WP22 之后接线 |
| 审批中心服务端状态机、`decision_seq` 持久化 | 19；未落地时 S3 按 M30 §11.2 降级，不伪造九态 |
| `/config` `/settings` 改造、`/sandbox`、`/plan` `/todo`、`/memory`、`/rewind`、`/mcp` 写操作 | WP03 / WP08 / WP09 / WP11 / WP14 / WP17；本计划只做只读或入口 |
| 新 token 估算器 / 上下文分段算法 | `/context` 只显示已有 `SessionStatsTokens` + `ContextUsage`；没有的数据不编造 |
| diff 并排双栏 / 折叠整文件 | 本计划只做单栏 + 高亮 + 词级；参考实现也没有 |
| 新 crate / 升级依赖 | CLAUDE.md 硬约束；`sha2` 已在 workspace 根 pin，粘贴存储复用；tauri 不进根 workspace |
| 改 `BuiltinSlashCommand` 的 serde 字段 / 顺序、旧 `/session` `/diff` 输出 | RPC 与扩展可见契约；只新增命令与旁路能力表 |
| 把模型自述“done”、Run 结束、后台任务完成当 Work 完成 | 契约 R1/R2/R8；四层语义永不合并 |

### 分发模型（实现前先读）

> 这一节记录 WP15 当时的分发设计。现行终端与命令行见[现行 Work 命令入口](#现行-work-命令入口)，无头模式见 [CLI 参考](../user/cli.md)。

WP15 核对时，`crates/kiana-rpc-print/src/print_mode.rs:716-735` 的 `try_panel_command` 只处理 `PrintOutputMode::Text` + `panel_commands::is_panel_command_text`；其他 `/xxx` 原样进入 `prompt`（发给模型）。v2 保留四类 `HeadlessPolicy`，并新增 Work 的读 / 写分流：

| 策略 | 行为 | 命令 |
|---|---|---|
| `Text` | 拦截、打印 stdout、exit 0；`--json` 时单行稳定 JSON（`kiana-json`） | `help` `status` `cost` `usage` `context` `autocompact`；`/work` 的只读子命令：`list` `status` `runs` `receipts` `evidence` `facts` `budget` `compile` `subpm` `handoff` `inbox` `return` `focus` `approvals` `decisions`（只读展示） |
| `Host` | 调用 `PrintRuntimeHost` 新默认方法；宿主返回 `None` 时按 `Unsupported` | `doctor` |
| `Unsupported` | stderr 一行 `/<name> is not available in non-interactive mode`，exit 2，**不调用模型** | `agents` `skills` `hooks` `theme` `queue`；`/work` 的写子命令：`create` `use` `submit` `verify` `rework` `acceptance` `close` `fork` `plan` `contract` `pause` `resume` `run-now` `accept` `abandon` `approve` `deny` `board` `memory` `pin` `unpin` `link` `schedule` `profile` `workspace` `portfolio` `grants` `recovery` `connector` `audit` `model` `integration` |
| `Prompt` | 交给模型（模板展开走 `substitute.rs`） | `init` `review`；其余 25 个旧内建逐项显式标 `Prompt` |
| 不在表内 | 维持现状：作为 prompt 发送（兼容） | 任意 `/foo`、扩展命令、技能、MCP prompt |

面板命令 `permissions` `tasks` `restore` 继续走现有 `execute_headless`。**TUI 里 `/work` 不再是一次性文本桥接**：键入 `/work` 进入 Work 前台（或显示当前 focus 的 ReturnView），写操作必须在面板内带目标 revision 确认；`/work` 的 headless 读路径不做乐观 UI，只打印账本快照，读不到就报结构化错误。

### 命令映射：TUI 词汇 ↔ WP21 封闭枚举（WP15 唯一真源）

**单一来源**：`protocol/manifest.json` 是方法与枚举的唯一来源（WP21 §7）；WP15 不自造线名。manifest 每条必须含 `name → kind(scope) → semantics → module(30/31) → phase → tui_status → desktop_status → doc_url`；本节的表是它的投影，CI 用 `scripts/check_work_command_map.py` 做双向比对（manifest 多一条/少一条都失败）。M30 §7.1 的每一行都应标明对应的 v3 线命令、读分区、明确登记的本地操作，或“未接入 · 阶段 · 文档链接”。未接入项在 UI 中只读、不可点击、不得静默回退到 legacy 名称；`work.get` 只是 legacy 只读投影（WP21 §6.13），不新增字段、不承载 obligations。

**envelope 与写面**：事件帧按 WP21 §6.2 的 15 字段 envelope；`command/result/error` 帧用各自 `{v,id,...}` 形状，不套事件 envelope。所有写走 `work.command` 统一形状（`work_uid, command, expected_revision?, expected_owner_epoch?, expected_graph_rev?+graph_hash?, acceptance_key?, payload, idempotency_key`），`command` 只接受 §6.8 的 31 个名字；审批另走 `approval.decide` / `approval.decide_batch`，焦点另走 `focus.*`。写成功只表示 `accepted{state:"held"}`，后续 `committed`；不得显示“已完成”。

**未完成义务（obligations）的唯一来源**：`return_view.get` 返回的第二段 `acceptance` 列表（WP21 §6.7），每项按模块 03 的验收条目形状；需要单读时用 `acceptance.get`。不新增 obligations 分区，也**不要求** `work.get` 返回 obligations。`/work status` 的“义务”字段由 `acceptance.get` + `return_view.get` 组装。

| M30 §7.1 行 | WP21 v3 线命令 / 读分区 | TUI | Desktop | 阶段 / 备注 |
|---|---|---|---|---|
| `list` | `foreground.snapshot.work_views`（分页读 `limits`） | 已接入 | 已接入 | S1/S2；`work.list` 仅 legacy |
| `create` | 经典 Work 会话本地执行，无 v3 方法 | 已接入 | 不适用 | S1；`/work create <目标>` 新建并选中 |
| `use` | `focus.use{expected_focus_epoch}` | 已接入 | 已接入 | S1/S6；冲突 `E_CONFLICT{current}` |
| `status` | `work.header` + `plan.frontier` + `acceptance.get` + `budget.get` + `receipts.list` | 已接入 | 已接入 | S2；四层分字段，不合并 |
| `runs` | 当前 Run：`work_views[].run_terminal`；历史 Run 无分区 | 部分接入 | 部分接入 | S4；历史列表未接入，文档 WP21 §6.7 |
| `submit` | `work.command{command:"acceptance.submit"}` | 已接入 | 已接入 | S4 |
| `verify` | `work.command{command:"acceptance.prove"}` | 已接入 | 已接入 | S4；无 `work.verify` |
| `accept` | 不提供（无 `work.accept`） | 不提供 | 不提供 | 验收只走 `acceptance.*` |
| `reject` | 删除（无 `work.reject`） | 删除 | 删除 | 用户否决走 `review.request_change` |
| `rework` | `work.command{command:"review.request_change"}` | 已接入 | 已接入 | S4 |
| `acceptance close/reconcile` | `work.command{command:"acceptance.close_or_reconcile"}` | 已接入 | 已接入 | S4；二次确认 + 审计 |
| `close` | `work.command{command:"work.archive"}` | 已接入 | 已接入 | S4；未验收关闭需二次确认 |
| `fork` | 经典 Work 会话本地执行，无 v3 方法 | 已接入 | 不适用 | S4；`/work fork <数字编号>` 创建分支工作 |
| `plan diff` | `plan.diff`（读） | 已接入 | 已接入 | S4 |
| `plan approve/reject/force-accept` | `work.command{command:"plan.approve" / "plan.reject" / "plan.force_accept"}`（改目标用 `plan.change_goal`） | 已接入 | 已接入 | S4；`graph_rev+graph_hash` CAS |
| `contract clarify/approve/change` | 未接入（31 名无 `contract.*`） | 未接入 | 未接入 | S4；文档 WP21 §6.8 |
| `pause` / `resume` | `work.command{command:"run.pause" / "run.resume"}`；`run.cancel` / `run.steer` 仅在运行中面板 | 已接入 | 已接入 | S4；工具执行中途禁止；无 `run.start` |
| `run-now/accept/abandon` | 未接入（无 `run.start`，无调度 accept/abandon） | 未接入 | 未接入 | S6；见下方“再跑一次” |
| `approvals` | `foreground.snapshot` + `inbox.list` + `detail.read{kind:"approval"}` | 已接入 | 已接入 | S3 |
| `approve` / `deny` | `approval.decide{decision_seq, decision}` | 已接入 | 已接入 | S3；deny 只是取值，不覆盖 allow |
| `board` | 本地 alt-screen，无 wire 命令 | 已接入 | 不适用 | S2；P18 为 TUI-only |
| `inbox` | `inbox.list`；写 `inbox.read` / `inbox.ack` | 已接入 | 已接入 | S2；读≠ack |
| `return` | `return_view.get` | 已接入 | 已接入 | S2；四段固定 |
| `receipts` | `receipts.list` / `receipts.get`；下钻 `detail.read{kind:"receipt"}` | 已接入 | 已接入 | S4 |
| `evidence` | 预览 `evidence.preview` 或 `detail.read{kind:"evidence"}` | 已接入 | 已接入 | S4；三层上限 |
| `facts` | `facts.list`；`work.command{command:"fact.correct"}` | 部分接入 | 部分接入 | S4；`invalidate` 无独立命令，未接入 |
| `budget` | `budget.get`；`budget.topup_temporary/topup_permanent/accept_partial/wait` | 部分接入 | 部分接入 | S5；`--release` 未接入 |
| `compile` | `compile.report` | 已接入 | 已接入 | S5 |
| `subpm` | `sub_pm.tree`（depth-1） | 已接入 | 已接入 | S5 |
| `handoff` | 读 `handoff.get`；生成无命令 | 部分接入 | 部分接入 | S5；生成未接入 |
| `memory` | 读 `memory_candidates.list`；写 `memory.candidate.promote`（approve）/ `memory.candidate.discard`（suppress） | 部分接入 | 部分接入 | S5；`delete` 与 `--search` 未接入 |
| `pin` / `unpin` | 未接入（无 pin 命令） | 未接入 | 未接入 | S5；pin ≠ focus |
| `link` | 本地生成深链 `kiana://w/{work_uid}`，无 wire 命令 | 已接入 | 已接入 | S2/S6；只预选 |
| `focus` | snapshot `focus` + `focus.use/renew/release` | 已接入 | 已接入 | S1/S6 |
| `schedule` / `profile` | 未接入 | 未接入 | 未接入 | S6；模块 30 D3A |
| `workspace` | 未接入 | 未接入 | 未接入 | S5；模块 30 D3A |
| `portfolio` | `portfolio.list`（只读） | 已接入 | 已接入 | S5；关系不产生授权 |
| `grants` | 仅 `approval.revoke_grant`；无列表分区 | 部分接入 | 部分接入 | S3；列表未接入 |
| `recovery` | 未接入（无读分区） | 未接入 | 未接入 | S5；九动作见 WP21 §6.12 |
| `connector` / `audit` / `model` / `integration` | 仅 `detail.read{kind:"audit"}` 读审计；其余未接入 | 部分接入 | 部分接入 | S6；模块 30 D3A |

证据读分区在 [`protocol/manifest.json`](../../../protocol/manifest.json) 中登记 `evidence.preview`。通用详情可用 `detail.read` 的 `evidence` 类型。服务端保留未登记的 `evidence.list` 和 `evidence.get` 兼容别名。

补充登记（不在 M30 §7.1，但模块 30 D3 操作引用）：`/work decisions` → `decisions.list`（读，S2，TUI/Desktop 已接入）；新增前必须先改 manifest 并补帮助页，否则不得出现在 `/help`。

**“再跑一次”的唯一路径**：不是 `run-now` 直接建 Run。用户在 ReturnView 选“再跑一次”时，TUI 发 `session.prompt{expected_focus_epoch, idempotency_key}` 作为新回合；若是计划层面的重跑，走 `work.command{command:"review.replan"}`。两条路径都不创建 Run、不写调度状态；`run-now` 的 AlreadyRunning 语义与调度 accept/abandon 在 v3 未接入前不提供按钮。Run 控制只认 `run.pause` / `run.resume` / `run.cancel` / `run.steer` 四个 v3 名，其中 pause/resume 已在 `/work pause|resume` 提供，cancel/steer 只作为运行中面板的显式动作（无 `/work run-now` 映射）。

**命名消歧**：M30 中“调度 accept/abandon”指等待验收态的排队决策，**不是**验收通过；TUI 显示名改为“接受排队 / 放弃调度”，wire 未接入；验收通过只能由 AcceptanceGate 产生，命令只可能是 `acceptance.*`。

### 依赖顺序（必须写进排期）

**WP21（协议）→ WP15 / WP22 → WP23 → WP24。**

- WP21 提供 v3 方法、`ForegroundSnapshot/Delta`、`limits`、错误形状；WP15（本计划，TUI）与 WP22（Desktop，模块 31）只消费同一份 `work_protocol.rs`，可并行。
- WP23 依赖 WP15 与 WP22 两端都能表达焦点 / lease / 冲突，再做同机多客户端接管。
- WP24 最后做 Work v1 只读消费端接线。
- WP21 未落地时：S1 用 `LocalForegroundSource` + 录制 fixture 验收，**不得声称跨进程 snapshot/delta 能力**；S3 的九态 / `decision_seq` 按 19 的落地情况降级。

## 现状（证据）

> 下列 Kiana 证据均为本分支实测；G1–G11 与 M30 §11.1 一致。日期 2026-11-27。

### 1. Work 对象、协议与前端缺口（G1–G11）

| 编号 | 现状 | 证据 |
|---|---|---|
| G1 | TUI 只有一次性文本桥接，没有 Workbench 面板 / 订阅 | `crates/kiana-interactive/src/interactive_mode/commands/panels.rs:12-32` 特判 `/work`，`:54-68` 调 `execute_headless` 输出文本；`crates/kiana-session/src/panel_commands.rs:81-111` 的 `tui:false` 只影响表格与补全 |
| G2 | Work RPC 只有 6 个审批 / 验收方法，缺 `list/create/use/status/runs/submit/close/fork`，也没有快照 / 订阅 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516`；`RpcCommandType` 33 个变体见 `rpc_types.rs:84`；`get_commands` 在 `rpc_mode.rs:1937` 未收录 Work 方法 |
| G3 | 没有 03 前台快照 / 增量协议；现有事件流是通用 `WireEvent` | `event_feed.rs:234`（`WireEvent {seq, channel, type, data}`）；容量 `DEFAULT_QUEUE_CAPACITY=4096`（:44）、`DEFAULT_DURABLE_CAPACITY=4096`（:46）、`MAX_AHEAD=1024`（:48）、`HEARTBEAT_INTERVAL_SECS=15`（:50）；publish :356，stringify :374/:433；无 `ForegroundSnapshot` |
| G4 | 没有收件箱 / 未读模型；03 的 `InboxItem` 未落地 | 全仓无 inbox 类型；`kiana.inbox` 是用户输入队列，不是注意力收件箱 |
| G5 | 没有 `app.work.*` 键位；Workbench 快捷键未注册 | `crates/kiana-tui/src/keybindings.rs:68` 47 个 `tui.*` id；`crates/kiana-config/src/keybindings/mod.rs:219` 的 `app_keybindings_for`（:234-406）无 work 项 |
| G6 | 没有 Workbench view model 与多面板布局；渲染只覆盖 `pending_user` | `code-tui-host.md` 渲染事实；`main_screen.rs` 单主区，`alt_screen.rs` 只服务选择器 / 预览 |
| G7 | 存在“裸 finish”旁路，直接把 Submitted 翻成 Accepted / Rejected | `crates/kiana-session/src/agent_session/work_api.rs:115-141`；`/work reject` 在 `panel_commands.rs:284` 调 `finish_work_verification(work_id,false)`；另见 `rpc_mode.rs:333/1501`（M18） |
| G8 | 终端通知只有 OSC 9 / OSC 7501 根记录，无 OSC 777、无审批通知语义 | `crates/kiana-tui/src/terminal.rs:347`；`program_status.rs:1-45`（`state[:app][:kind][:msg]`，msg 2048 字节） |
| G9 | 无 focus lease、无 client 注册、无多端冲突处理 | 24 的 client 模型未接入 TUI；`event_feed` 只有 bearer 级鉴权 |
| G10 | 无 `kiana-json` 的 Workbench 协议类型与 fixture | `crates/kiana-session-core/src/` **没有** `work_protocol.rs`（本分支 `ls` 核对）；共享类型应落该 crate（`kiana-interactive` 与 `kiana-rpc-print` 都已依赖），不以 `kiana-rpc-print` 承载 |
| G11 | 端侧共享读模型缺失：ReturnView / InboxItem / CompileReport / FactVersion / PortfolioSnapshot / HandoffPacket 与 Receipt / EvidenceManifest / GateOutcome / AcceptanceKey 均无落地类型 | 全仓检索无对应结构；现有仅 `WorkVerdict` / `WorkAcceptanceDecision`（`crates/kiana-session/src/subagent/verify.rs:88`）、`WorkEvidence`（`crates/kiana-session/src/subagent/work.rs:379`） |

### 2. 命令表面

- `crates/kiana-core/src/slash_commands.rs:114` 的 `BUILTIN_SLASH_COMMANDS` 共 25 项；`BuiltinSlashCommand`（:73-86）只有 `name/description/argument_hint`，注释明写“字段顺序是序列化契约”；`table_has_the_25_builtin_entries_in_order`（:183）逐项断言。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881` 的 `dispatch_submit` 是手写 if 链；`/help` `/status` `/cost` `/usage` `/context` `/doctor` `/autocompact` `/init` `/review` `/agents` `/skills` `/hooks` `/theme` **全部没有分支**。
- `docs/wiki/user/interactive-mode.md:141` 与 `:372` 仍明写“本仓库没有 `/help` 斜杠命令”，落地后必须改。
- 自动补全：`interactive_mode.rs:2408` `create_base_autocomplete_provider`；`:2363-2372` 把内建表 + `PANEL_COMMANDS` + `queue` 合成 `builtin_names`；`:2448` 单独加 `queue`；扩展同名冲突诊断在 `:2359-2406`。
- 面板命令：`crates/kiana-session/src/panel_commands.rs:81-108` 的 `PANEL_COMMANDS` = `permissions`(tui=true) `tasks`(tui=true) `work`(tui=false) `restore`(tui=false)；`is_panel_command_text` :125；`execute_headless` :143；`/work` 用法 :110-111；headless 仅 `list/use/create/clear/无参状态`（:172 起），`/work reject` 在 :284。
- print 模式：`crates/kiana-rpc-print/src/print_mode.rs:108-114` 的 `PrintOutputMode { Text, Json }`；`try_panel_command` :716-735（:722 只拦截 Text + 面板命令）；调用点 :781、:803。
- `kiana doctor`：`crates/kiana-coding-agent/src/doctor.rs:1309` `DOCTOR_HELP`、:1322 `is_doctor_command`、:1327 `run_doctor_command`；`Check` :99，`ok/warn/fail` :112/122/132；无 `--json`。
- `/autocompact` 底座已存在但无命令：`session_controls.rs:323` `set_auto_compaction_enabled`、:328 `auto_compaction_enabled`；`settings/mod.rs:2166` `get_compaction_enabled`、:2188 `set_compaction_enabled`；默认 `compaction.enabled=true`（`settings/defaults.rs:185-189`，字段 :41-48）；footer 标记 `components/footer.rs:548`、:730-731。
- 可复用成本 / 用量：`interactive_mode/commands/session.rs:118-330` 已用 `get_session_stats()` + `compute_cache_waste` + `get_usage_cost_breakdown`（:128）；后者在 `crates/kiana-session-core/src/usage_totals.rs:283`，`UsageTotals` :61-72，`UsageCostBreakdownEntry` :158-168。
- `SessionStats`：`crates/kiana-session/src/agent_session/types.rs:563-589`；`SessionStatsTokens` :591-605；`ContextUsage` 在 `crates/kiana-ext-api/src/types.rs:123-134`（`tokens` / `percent` 都是 `number | null`）。
- prompt 模板：`crates/kiana-resources/src/prompts/mod.rs:61-74`；参数替换已实现于 `prompts/substitute.rs:29-31`（`$ARGUMENTS` / `$@` / `$N` / `${@:2}` / `${N:-default}`），不要重写；`/skill:<name>` 展开 `agent_session/commands.rs:18`；图片归一化 `:168`。
- 项目指令候选：`crates/kiana-resources/src/loader/context_files.rs:43-49` 的 `CONTEXT_FILE_CANDIDATES`（首选 `AGENTS.override.md`，次选 `AGENTS.md`），:58 取第一个可读项。
- 信任设施：`crates/kiana-config/src/trust/manager.rs:71-72` `ProjectTrustDecision = Option<bool>`、:512 `ProjectTrustStore::get(cwd)`；`trust/project_trust.rs:247` `resolve_project_trusted`。

### 3. 队列与粘贴

- 批量出队不完整：`crates/kiana-interactive/src/interactive_mode/render.rs:1772-1806` `restore_queued_messages_to_editor(abort, current_text)` 先 `clear_all_queues()`（:1710-1727），把 steering / follow_up **和** `compaction_queued_messages`（:1715）并成文本，用 `\n\n` 连接后 `set_text`（:1795）。丢失图片、粘贴 marker 身份、compaction 归属、光标落点。
- 会话队列：`crates/kiana-session/src/agent_session/session_queue.rs:91-99` 的 `queued_user_messages()` 只返回 `{id,text}`；`clear_queue()` :65 只返回文本；`edit_queued_user_message` :102-129 注释明写“retaining the delivery mode and attachments”；`steer`/`follow_up` 已接受 `images`（:10-42）。
- 交互侧提交从不带编辑器图片：`interactive_mode.rs:3524`、`input.rs:424-429`、`commands/mod.rs:1225-1231`、`render.rs:1924-1932` 都只设 `streaming_behavior`/`preflight_result`；唯一带 `images` 的是 initial-message 路径 `interactive_mode.rs:3494`。`PromptOptions.images` 定义 `agent_session/types.rs:501-513`；`ImageContent` 在 `crates/kiana-ai/src/types.rs:405-414`。
- 图片粘贴写临时文件、插入路径：`input.rs:168-187`（`kiana-clipboard-{uuid}.{ext}`，:176-186）；`handle_clipboard_paste_with` :332-388 最终只 `insert_text_at_cursor(&text)`。
- 粘贴折叠硬编码：`crates/kiana-tui/src/components/editor/mod.rs:2460` `handle_paste`；:2528 `if pasted_lines.len() > 10 || total_chars > 1000`；marker :2533-2537；`expand_paste_markers` :2550；`get_expanded_text` :1159；历史 100 条上限 :1215；提交用 `get_expanded_text()`（`input.rs:398`、:474）。
- 设置 schema：`settings/schema.rs:700-709` `TerminalSettings`、:713-716 `ImageSettings`、:725-728 `UiSettings`（只有 `locale`）、:735-738 `NotificationsSettings`（只有 `enabled`）、:755-759 `MarkdownSettings`；**没有** `statusLine`/`terminalTitle`/`diff`/`paste`/`accessibility`/`workbench` 命名空间。`theme` 读写 `settings/mod.rs:1885`/`:1891`、:2846 `get_theme_paths`。

### 4. 渲染、主题与键位

- diff：`crates/kiana-ui-kit/src/diff.rs:104-109` 的 `RenderDiffOptions` 只有 `file_path: Option<String>`；:253 `render_diff(diff_text, _options)` 参数完全未使用，单栏、无高亮、无词级；现有测试 `crates/kiana-ui-kit/tests/diff.rs`。
- 主题：`crates/kiana-theme/src/theme.rs:1214` `builtin_themes()`（dark/light + `SYSTEM_THEME_NAME` 动态项：重导出 :124、构造 :1264-1272）；:1584 `load_theme_from_path`、:1654 `resolve_theme_setting`、:1872 `set_theme`、:1898 `set_theme_instance`；schema 校验 `theme_schema.rs`（缺 token 报错 :1396，未知 token :1724）。
- 主题选择器是死代码：`crates/kiana-interactive/src/components/theme_selector.rs:74` `ThemeSelectorComponent`、:85 `new`；唯一实例化在 `crates/kiana-interactive/tests/components_small_selectors.rs:691/749/1263`。
- `/settings` 已有主题预览 / 应用：`interactive_mode/commands/settings.rs:1156` `apply_theme_setting`、:1177 `preview_theme`、:700 调用点；`/theme` 是把已有能力接到独立命令 + 专用选择器。
- footer / 标题：`components/footer.rs:548`、:730；工厂接口 `crates/kiana-ext-api/src/ui.rs:433` `FooterFactory`、:702 `set_footer`；终端标题硬编码 `"{APP_TITLE} - {名称} - {cwd_basename}"`（`interactive_mode.rs:3802-3817`）。
- 键位：`crates/kiana-config/src/keybindings/mod.rs:349` `add("app.session.rename", one("ctrl+r"))`；`interactive_mode.rs:832` 把 `app.message.dequeue` 映射到 `shell.edit_queue`。M30 §7.2 已核对：`kiana-tui/src/keybindings.rs:68` 的 47 个 `tui.*` 与 `mod.rs:234-406` 的 44 个唯一 `app.*` 中，`ctrl+p`/`ctrl+s`/`ctrl+a`/`ctrl+r`/`ctrl+o`/`ctrl+t`/`ctrl+x`/`ctrl+g`/`ctrl+d`/`ctrl+z`/`shift+tab`/`Esc`/`F3` 均已占用；`F2/F4–F12` 与 `alt+1..9` 未占用。Workbench 新增键**不得重绑定任何现有 id**。
- 渲染调度：主屏逐行 diff（`main_screen.rs`），`MIN_RENDER_INTERVAL_MS` 16（`code-tui-host.md` §1/§2）；host 10ms pump；`alt_screen.rs` 目前只用于选择器 / 预览；`render_core` 仅 `pending_user` 为生产路径。
- 通知：只写 OSC 9（`terminal.rs:347`）与 OSC 7501（`program_status.rs:1-45`）；OSC 52/777 关闭；无审批通知语义、无 ack。
- `Cargo.toml`：`sha2 = "=0.11.1"` 已在 workspace 根 :108 pin 且被 `kiana-ai` 等使用；粘贴存储直接复用，不新增依赖。`kiana-session-core` 已有 `kiana-json`；`kiana-session` 依赖 `kiana-core`（`crates/kiana-session/Cargo.toml:27`），能力表不能反向放 `kiana-core`。

## 可抄来源

> 路径均相对当时的 `reference_project/` 目录。许可“无”= 该项目根目录没有 LICENSE 文件（旧版已 `ls` 确认，本计划沿用）；`codex/`、`gemini-cli/` 为 Apache-2.0；其余项目许可**未核对**，按用户指示照抄不误，只在表中如实标注。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/components/HelpV2/HelpV2.tsx:20-55/82-141`、`HelpV2/Commands.tsx:17-80`、`HelpV2/General.tsx:5-16` | 无 | 帮助两页（General 一屏 + Commands 列表）；`maxHeight=floor(rows/2)`（:30）、Tab 构造（:82-121） | ratatui 重写；按 `unicode-width` 截断不切断 UTF-8；数据来自能力表并集 | `kiana-interactive/src/components/help_dialog.rs`、`interactive_mode/commands/help.rs` |
| `ClaudeCode/src/commands/init.ts:6-27/28-224`、`commands/review.ts:10-45` | 无 | `/init` 单阶段与分阶段提示词；`/review` 的 `gh pr list/view/diff` 审查指令与固定输出格式 | 目标文件改 `AGENTS.md`；先实现单阶段；`/review` 空参数先 `gh pr list`，`gh` 不可用退回 `git diff` | `kiana-resources/src/prompts/builtin/{init,review}.md` |
| `ClaudeCode/src/commands/cost/cost.ts:1-24`、`components/Settings/Status.tsx:19-56/102-240`、`components/Stats.tsx:452/835-905`、`commands/context/context.tsx:1-63` | 无 | `/cost` 总成本；Status 的字段分区；Stats 的 token 分桶；`/context` 交互与 headless 共用 formatter | 只借 section 顺序与字段选择；`Settings/Usage.tsx` 是订阅额度条，**勿抄**；未知不显示 0% | `kiana-session/src/readonly_commands.rs`、`kiana-interactive/src/components/status_dialog.rs` |
| `ClaudeCode/src/screens/Doctor.tsx:100-166/259/528`、`utils/doctorDiagnostic.ts` | 无 | `/doctor` 逐项状态 + 修复建议（`Fix:` :528），检查中提示 | 复用 `doctor.rs` 的 `Check/ok/warn/fail`；新增 `--json`；print 通过 `PrintRuntimeHost::doctor_report` 注入 | `kiana-coding-agent/src/doctor.rs`、`kiana-rpc-print/src/print_mode.rs` |
| `ClaudeCode/src/components/agents/AgentsMenu.tsx`、`components/skills/SkillsMenu.tsx`、`components/hooks/HooksConfigMenu.tsx`、`components/mcp/MCPSettings.tsx` | 无 | 四类只读菜单：agent（名称 / 来源 / 模型 / 工具）、skill、hook（事件 / matcher / 命令）、MCP（server / 状态 / tool 数） | 只读版 + 来源路径 + 诊断；`/mcp` 保持扩展优先，只升级 fallback；写操作不做 | `components/{agents,skills,hooks}_dialog.rs`、`interactive_mode/commands/panels.rs` |
| `ClaudeCode/src/utils/pasteStore.ts:8-104` | 无 | 粘贴内容按 sha256 前 16 位命名、`0o600`、内容寻址、`cleanupOldPastes` | 存 `~/.kiana/paste-cache/<hash>.txt`；`store/retrieve/cleanup`；相同内容共享文件；清理不跟随符号链接 | `kiana-tui/src/components/editor/paste_store.rs` |
| `ClaudeCode/src/utils/imagePaste.ts:30/96/124/324/351`、`utils/history.ts:59`、`utils/handlePromptSubmit.ts:178`、`utils/Cursor.ts:326-341` | 无 | 剪贴板图片读取、`[Image #N]` marker、提交前 prune、chip 光标原子移动；**不**插入路径 | 编辑器附件表 + 提交进 `PromptOptions.images`；不再写临时文件；保留 `blockImages` / `autoResize` | `kiana-interactive/src/interactive_mode/input.rs`、`kiana-tui/src/components/editor/mod.rs` |
| `ClaudeCode/src/utils/messageQueueManager.ts:359-484`、`components/PromptInput/PromptInputQueuedCommands.tsx:1-116` | 无 | `popAllEditable`：队列文本 + 当前输入合并、光标偏移、还原图片与粘贴内容、保留不可编辑项 | 补 images、光标、compaction 归属；空队列 no-op；不重复投递 | `kiana-session/src/agent_session/session_queue.rs`、`interactive_mode/render.rs` |
| `ClaudeCode/src/components/ThemePicker.tsx:30-76/139-212` | 无 | 主题选择器 `usePreviewTheme`（preview/save/cancel）、三块样例、即时预览 | 接活 `ThemeSelectorComponent`；Enter 保存、Esc 回滚；预览高亮键不得抢全局 `ctrl+t` | `interactive_mode/commands/theme.rs`、`components/theme_selector.rs` |
| `ClaudeCode/src/utils/hooks.ts:4574-4663`、`commands/statusline.tsx:5-22` | 无 | `executeStatusLineCommand`：信任门、stdin JSON、5s 超时、stdout 逐行 trim、失败保留上一帧 | 命令型 statusline 走 `kiana-json`；超时可配；仅受信 workspace 执行；失败不显示堆栈 | `components/footer.rs`、`settings/schema.rs` |
| `codex/codex-rs/tui/src/bottom_pane/status_line_setup.rs:57-169/180/244/299-360` | Apache-2.0 | `StatusLineItem` 枚举（kebab-case）+ `description()` + 预览 + 多选设置视图 | 作为 `statusLine.type="items"` 的 item 蓝本；首版只实现 Kiana 有数据的项 | `settings/schema.rs`、`components/status_line_setup.rs` |
| `codex/codex-rs/tui/src/diff_render.rs:296/311-432/442-539/815-864`、`render/highlight.rs`、`render/line_utils.rs` | Apache-2.0 | 结构化 diff、增删统计、按文件渲染、背景色量化、语法高亮与换行行号 | 抄“行对象 + 高亮 + 换行”骨架；默认开关全关、字节兼容 | `kiana-ui-kit/src/diff.rs`、`diff/render.rs` |
| `ClaudeCode/src/components/StructuredDiff/Fallback.tsx:81-254/349/423` | 无 | 词级 diff（`diffWordsWithSpace`、`calculateWordDiffs`、`numberDiffLines`） | 只抄词级 LCS 思路，Rust 实现；`diff.wordLevel` 开关 | `kiana-ui-kit/src/diff/word.rs` |
| `codex/codex-rs/tui/src/bottom_pane/command_popup.rs:22/79-215/334`、`slash_command.rs:175/264/344` | Apache-2.0 | 命令弹窗、别名、过滤顺序、`supports_inline_args()`、`available_during_task()` | 用其属性维度补能力表；不重写 autocomplete | `kiana-core/src/slash_commands.rs`、`interactive_mode.rs:2408` |
| `codex/codex-rs/tui/src/clipboard_paste/text.rs:1-110` | Apache-2.0 | 带 deadline 的剪贴板读取、WSL 读取、长度上限 | 抄超时 + 长度上限；Kiana 已有 `ClipboardSource` seam | `interactive_mode/input.rs` |
| `gemini-cli/packages/cli/src/ui/themes/theme-manager.ts:94-188/793` | Apache-2.0 | 自定义主题缺 token 时按默认色板合并、来源列表 | 缺 token 继承 dark；`/theme` 显示 builtin/custom 来源 | `kiana-theme/src/theme.rs` |
| `gemini-cli/packages/cli/src/ui/layouts/ScreenReaderAppLayout.tsx:21-47`、`codex/codex-rs/tui/src/screen_reader.rs:1-5/43-95`、`gemini-cli/packages/cli/src/ui/themes/builtin/no-color.ts:11-27`、`goose/ui/desktop/src/components/ToolApprovalButtons.tsx:8-26/109-142` | Apache-2.0（goose 未核对） | 线性朗读顺序、读屏探测（450ms 超时）、无颜色主题、按钮文案 message id | 直接用于 a11y 模式；审批按钮文案走 i18n；探测失败不阻塞 | `kiana-interactive/src/workbench/a11y.rs`、`kiana-tui/src/theme/` |
| `ClaudeCode/src/components/VirtualMessageList.tsx:71-73/132-172`、`codex/codex-rs/tui/src/transcript_reflow.rs:1-13` | 无 / Apache-2.0 | 高度缓存随宽度失效；单一测量锚点；resize 由源重建 | 用于长列表 / 全屏 transcript；压缩后重建锚点；不与账本事件顺序冲突 | `kiana-tui/src/components/virtual_list.rs`、`main_screen.rs` |
| `opencode/specs/v2/event-stream-architecture.md:43,62,72,86,132,221-222`、`ag-ui/docs/concepts/interrupts.mdx:68-103/126-141`、`OpenHands/src/hooks/use-connection-error-grace-period.ts:12,26-30`、`opencode/packages/protocol/test/session-cursor.test.ts:5` | 未核对 | 每订阅者 cursor、慢订阅者显式溢出、重连不静默丢事件；interrupt resume 幂等；传输断开不等于 agent 失败；游标契约测试 | 用于 Work 事件流 / 收件箱 / 断线文案；Kiana 还要 watermark、decisionSeq、token 单次性 | `kiana-session-core/src/work_protocol.rs`、`kiana-interactive/src/workbench/source.rs` |

## 验收条件

> 约定：所有 `cargo nextest` 在仓库根目录执行；新增测试路径相对仓库根；`-E 'test(/.../)'` 用正则形式。每条 AC 必须含**负向**（非法 / 未授权 / 超时 / 损坏 / 旧数据）或**兼容**（旧配置 / 旧快照 / 旧会话）用例；只有 happy path 不合格。写 stdout / 磁盘 / 协议流的 JSON 一律走 `kiana-json`；新增文件出现 `serde_json::to_string` 直接判失败（测试内解析除外）。Work AC 使用录制 fixture 或真实 `AgentSession` / `DurableWorkStore`，M30 §11.2 标 blocked 的对象不得 mock 验收。

### WP15-AC01 协议线格式与 `kiana-json`（S1）

- **场景** Given 录制 fixture：1 个 `ForegroundSnapshot` + 3 个 `ForegroundDelta`（含 1 个未知 `kind`）；When 编码、解码、按 `seq` 重放；Then 五个 `ForegroundEvent` 变体全部出现，未知 kind 跳过并计数，不 panic。
- **验证方式** `cargo nextest run -p kiana-session-core -p kiana-interactive -E 'test(/work_protocol|workbench_replay/)'`；测试 `crates/kiana-session-core/tests/work_protocol.rs::{golden_roundtrip,envelope_fields,event_variants}`、`crates/kiana-interactive/tests/workbench_replay.rs::{replay_monotonic,unknown_kind_forward_compat,resync_threshold_from_limits}`。
- **通过判据** 所有 JSON 由 `kiana_json::stringify` 输出且键序稳定；`seq`/`watermark`/`owner_epoch` 是 JSON number（不是字符串）；envelope 含 WP21 §6.2 全部 15 字段 `schema_version/kind/type/work_uid/contract_hash/revision/owner_epoch/seq/watermark/origin/ids/invalidates/evidence_refs/payload/trace_id`（本计划不裁剪、不增字段）；重放后 `last_seq == to_seq`；把 fixture 的 `limits.event_retention` 改为 10、`limits.max_line_bytes` 改为 1 KiB 后，同一 gap 触发全量 resync（证明阈值不是硬编码）。
- **负向** 篡改 `seq` 造成 gap → 进入 `E_RESYNC_REQUIRED`；未知 `kind` → 不崩溃、不构造未知对象；`schema_version` 不支持 → 只读 + `E_UNSUPPORTED_SCHEMA`。
- **兼容** 不改现有 `WireEvent` / `event_feed` 的 JSONL envelope；`kiana-rpc-print` 现有 envelope 测试全绿。

### WP15-AC02 四层完成语义与“UI 不宣称完成”（S1/S2/S4）

- **场景** Given 状态矩阵：WorkLifecycle 10 态 × RunStateView 5 终态 × ReceiptStatusView 5 态 × Verdict 3 态 / GateOutcome 5 态；When 渲染 Work 卡、Work 头与详情；Then 四层各自独立成字段，不合并成单一“状态”，Unknown 显式。
- **验证方式** `crates/kiana-interactive/tests/workbench_state_matrix.rs` 生成 insta 快照（状态矩阵 × 尺寸 120×40 / 80×24）；`cargo nextest run -p kiana-interactive -E 'test(/workbench_state_matrix/)'`。
- **通过判据** 每个矩阵单元的快照中四层字段都存在且值来自 fixture；`Partial` 与 `Unverified` 的渲染文本不得含 `完成` / `done` / `Accepted`（大小写不敏感扫描）；`UserAcceptedUnverified` 必须同时显示 `Unverified`；`NeedsManualReconciliation` 必须显示待对账动作。
- **负向** 某层数据缺失 → 该层显示 `Unknown` + “不可判定”，不得从其他层推断；陈旧事实（Historical）不得显示为当前。
- **兼容** `workbench.enabled=false`（默认）时现有 TUI 输出与改动前逐字节相同；即使 `enabled=true & readonly=true` 的只读投影也不得改旧快照。

### WP15-AC03 空态、错误态与未知（S2）

- **场景** Given 五类空态：无 Work；有 Work 但都不需要我；账本不可读（`ReadGap`）；焦点悬空（`RepairRequired`）；过滤后为空。Given 六类结构化错误：`E_CONFLICT{current}`、`E_RESYNC_REQUIRED`、`E_CAPABILITY_DENIED`、`E_NOT_FOUND`、`E_RATE_LIMITED{retry_after_ms}`、`E_UNSUPPORTED_SCHEMA`。
- **验证方式** `crates/kiana-interactive/tests/workbench_empty_states.rs`（5 个快照）、`workbench_errors.rs`（6 个快照 + 动作断言）；`cargo nextest run -p kiana-interactive -E 'test(/workbench_(empty_states|errors)/)'`。
- **通过判据** 五类空态标题与下一步动作各不相同；账本不可读时**不得**显示 `No work` / `暂无 Work`；错误面统一按 §6.12 投影为 `UiError` 8 字段（`state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`，snake_case），`current`/`retry_after_ms` 以 `message_args` 原始值呈现、不新增字段；每个错误显示建议动作，`E_CONFLICT` 显示 `current`（当前焦点 / revision / epoch），`E_RATE_LIMITED` 显示 `retry_after_ms`；`E_CAPABILITY_DENIED` 不泄露 Work 列表。
- **负向** 账本读取失败但列表为空 → 必须判为 `ReadGap`；焦点标记被裁剪 / fork / 导入多义 → 显示 `RepairRequired`，不得自动选“最近 Work”；修复中不得把旧焦点显示为有效。
- **兼容** headless `/work list` 的空输出保持旧文本（`Text` 策略），TUI 新空态不影响 print 模式。

### WP15-AC04 断线、重连与恢复（S6，跨进程客户端）

- **场景** Given 跨进程 JSONL 客户端（fake source / fake transport）；When 传输断开、写命令在途、daemon 重启、审批在断线期间过期；Then UI 显示只读 / 离线 / 数据可能过期，在途写标“未确认”，不显示成功或失败结论。
- **验证方式** `crates/kiana-interactive/tests/workbench_disconnect.rs::{transport_loss_is_not_failure,reconnect_under_5s,pending_write_not_confirmed,gap_triggers_full_resync,recovery_actions_map}`；`cargo nextest run -p kiana-interactive -E 'test(/workbench_disconnect/)'`。
- **通过判据** 断开时横幅含“只读 / 离线 / 可能过期”，不得含“Work 失败”；重连到可继续操作 ≤5s（注入时钟 / IO）；在途写恢复后要么确认、要么显示 `E_CONFLICT{current}` 并让用户重试，绝不显示 `Accepted`/`Rejected`；九类恢复动作按 R82 映射且互斥，过期动作被拒绝；daemon 重启必须显式选择，默认取消，不重放已产生副作用。
- **负向** 断线期间审批过期 → 重连后不可批准，显示 `Expired` / `Invalidated`；watermark 落后超阈值 → 全量 resync；重放不得重复执行副作用（计数器 / 文件写入各一次）。
- **兼容** 进程内 `LocalForegroundSource` 不显示断线横幅（不适用）；`workbench.enabled=false` 时无新增横幅，`enabled=true & readonly=true` 只有只读提示横幅。

### WP15-AC05 ReturnView 四段、焦点与 lease（S1/S2/S6）

- **场景** Given 一份 `return_view.get{work_uid}` 录制 fixture，wire 键恰为 `work, objective, acceptance, last_decision, unseen_receipts, stale_facts, generated_at_ms`；When 为某个 `work_uid` 打开 ReturnView；Then 只渲染契约四段：①回执 `unseen_receipts`（条目按模块 03 形状，携带 `receipt_id`）、②未完成义务 `acceptance`、③环境差异（`work.evidence_staleness` + 各证据 `observed_version`，经 `detail.read kind=evidence` 下钻）、④未决事实 `stale_facts`；`objective` / `last_decision` 只作上下文，不构成第五段。Given `foreground.snapshot` 含三条 `work_views`；When 决定“回到终端先看哪个 Work”；Then 沿用 `work_views` 的优先级顺序（WP21 §6.5：`attention_summary.blocking DESC` → `inbox_counts.needs_user DESC` → `inbox_counts.failure DESC` → `inbox_counts.receipt DESC` → `work_uid ASC`），**只读快照字段，不读 ReturnView，也不使用 `waiting_on_user` / `open_obligations` / `last_activity_ms`**（`return_view.get` 按 `work_uid` 单 Work 取，不是跨 Work 列表）。When 另一端持有 focus lease；Then `/work use` 返回 `E_CONFLICT{reason:"focus_epoch_mismatch", current{work_uid, focus_epoch, owner_client_id}}`，不覆盖。
- **验证方式** `crates/kiana-interactive/tests/return_view.rs::{four_segments_exact,field_by_field_fixture,no_counts_no_summary,zero_model_calls,priority_order_is_exact}`；`focus_lease.rs::{lease_ttl_10min,heartbeat_60s,expired_epoch_rejected,concurrent_use_one_winner,view_pin_local_only,deep_link_preselects}`；`cargo nextest run -p kiana-interactive -E 'test(/return_view|focus_lease/)'`。
- **通过判据** ReturnView wire 键集合精确等于 7 个，四段逐字段与 fixture 相等（字段级一致，含数组顺序）；fixture 与渲染中均不出现 `unread_count/receipt_count/stale_count/budget_delta/since_you_left/model_tokens`，不生成“离开期间 N 件事”摘要，数量只能由客户端对已收到列表本地 `len()`，不上 wire、不进 fixture；fake provider `request_count == 0`（零模型调用、零 token，provider 侧无请求）；三条 `work_views` 的优先级排序与元组逐项一致；lease TTL 10 分钟、心跳 60 秒、`owner_epoch` 单调；并发 `focus.use` 只有一个赢家，失败方错误按 §6.12 投影为 `UiError` 8 字段（`state=conflict`）；`view_pin` 只落本地（不写账本、不跨端）；深链只预选，不自动切焦点；`alt+1..9` 仅在 `FocusResolution::Required` 时列出前 9 个候选，且有 `/work use` 等价路径。
- **负向** 过期 epoch 的写命令被拒绝并返回 `E_CONFLICT`（不是裸 `conflict` 字符串）；ReturnView 出现 `waiting_on_user`、任何计数字段或摘要文本 → 契约测试失败（对齐 WP24 负向 `waiting_on_user_not_in_return_view`）；lease 被回收后旧客户端只能只读；`pin` 不改变 focus，解除 pin 不影响 focus；深链指向不存在 / 未授权 Work → 只读错误，不切换。
- **兼容** 现有 `/work use` 语义保留；v3 的 `focus.use` 必填 `expected_focus_epoch`，缺失、`null` 或写成 `expected_epoch` 一律 `E_INVALID_PARAMS`，无 lease 保护的旧行为仅存在于 legacy（`schema_version < 3` 且授予 `legacy.focus_no_lease`），v3 不回退。

### WP15-AC06 收件箱、通知与注意力分级（S2/S3/S6）

- **场景** Given 两类对象：`InboxItem` 以 `(work_uid, kind, dedup_key)` 键控，含 `priority` / `deadline_at` / `invalidates` / `fold` / `last_event_seq`；`Notification`（27 outbox）以 `id` 键控，含 `seen` / `dismissed` / `acted`。When `inbox.read`、`inbox.ack`、`notify.ack`；Then **收件箱未读只由 `inbox.read` 清除**：`inbox.ack` 不清未读；**通知未读只由 `notify.ack` 的 `seen` 清除**：`dismissed` / `acted` 不清未读；两类对象互不写对方字段；v3 无 `inbox.snooze`。
- **验证方式** `crates/kiana-interactive/tests/inbox.rs::{unread_cleared_only_by_read,ack_does_not_clear_unread,dedup_key_collapses,inbox_notification_disjoint}`；`attention.rs::{levels_order,throttle_6_per_hour,same_work_90s,blocking_exempt_audited,immediate_never_merged,progress_merge_window}`；`cargo nextest run -p kiana-interactive -E 'test(/inbox|attention/)'`。
- **通过判据** 边界 AC：`InboxItem` 与 `Notification` 是两个不共享字段、不共享未读语义的对象类；`inbox.read` 幂等，重复调用不改变已读时间线；`inbox.ack{action}` 不改 `read`；`notify.ack{id, fact: seen|dismissed|acted}` 首次写赢，且不写收件箱、不写回执；同一 `dedup_key` 只产生一条；四档 `Passive/Inbox/Active/Immediate` 顺序正确；每客户端每小时 Active+Immediate ≤6，同 Work 间隔 ≥90s；阻塞审批 / 安全 / 失败豁免但写审计；`Immediate` 永不合并；进度合并 30s / 5min、上限 20；默认分页 20 条、单页 ≤16 KiB。
- **负向** 无 `inbox.read` 时 `inbox.ack` / `notify.ack(seen)` 都不得清收件箱未读；无 `notify.ack(seen)` 时 `dismissed` / `acted` 不得清通知未读；超预算 → 降级并记审计，不得静默丢弃；阻塞审批不得被节流；重复事件不产生重复项；`notify.ack` 旧 fact 不覆盖已落库的新 fact。
- **兼容** 通知开关关闭时不产生 OSC 9；收件箱不改变会话输入队列（`/queue`）的语义。
- **上游订正** M30 §8.3 / §11.2 S2 的“未读只由 `Seen` 清除，`Dismissed` 不影响未读”把 `InboxItem` 与 `Notification` 混成同类，需按本条拆开更正（WP15 只消费，不改 M30）。

### WP15-AC07 `/work` 子命令映射与删除裸 accept/reject（S1–S4）

- **场景** Given M30 §7.1 的每一行（含扩展族逐项）与 WP21 `protocol/manifest.json`；When 逐条从 TUI 与 headless 调用；Then 每行命中“命令映射”表中的唯一登记：已接入行落到 manifest 中存在的 v3 方法 / 读分区，未接入行只显示“未接入 · 阶段 · 文档链接”；所有写命令走 `work.command` 或 `approval.decide`，带 `idempotency_key` 与目标 `work_uid` / revision；`/work accept` 与调度 `accept/abandon` 不提供，`/work reject` 删除，`/work rework` 走 `review.request_change`；验收只经 `acceptance.*`。
- **验证方式** `crates/kiana-interactive/tests/work_commands.rs::{every_m30_row_registered,wire_names_subset_of_wp21_manifest,unconnected_rows_have_phase_and_doc,decisions_listed,writes_show_target_revision,accept_absent,scheduling_accept_renamed,reject_removed,rework_goes_through_change_request,no_legacy_work_get}`、`crates/kiana-interactive/tests/g7_regression.rs::tui_never_calls_finish`（spy `finish_work_verification`）；`cargo nextest run -p kiana-interactive -E 'test(/work_commands|g7_regression/)'`。
- **通过判据** 映射表的行集合与 M30 §7.1 行集合一一对应（扩展族按 10 项展开），由 `scripts/check_work_command_map.py` 与 manifest 双向比对；已接入行的每个 wire 名都在 17 个读分区 / 19 个方法名或 31 个 `work.command` 名内，未接入行必须有 `phase` 与 `doc_url`；`/work accept` 返回用法错误，Work 生命周期不变；调度 `accept/abandon` 的显示名为“接受排队 / 放弃调度”且不可点击；`/work reject` 返回用法错误且 **0 次**调用 `finish_work_verification`；`/work rework` 走 `RequestChange`，不直接改状态；验收写只出现 `acceptance.submit/prove/close_or_reconcile/accept_unverified`；`run-now` 不提供，“再跑一次”只走 `session.prompt` 或 `review.replan`；所有写命令在确认页显示“对哪个 Work / 哪个 revision / 什么效果”。
- **负向** manifest 出现表外命令名 → 映射测试失败；点击未接入项或静默回退 legacy 名称 → 失败；缺 `idempotency_key` → 本地拒绝，不发请求；stale revision → `E_CONFLICT{current}`，不覆盖；无权限 → `E_CAPABILITY_DENIED` 且不回显 Work 内容；`/work approve` 无 `--decision-seq` → 拒绝。
- **兼容** `workbench.enabled=false` 时 headless 的 `list / create / use / status` 旧文本与旧行为保留（legacy，标 deprecated）；`enabled=true` 后新映射生效，未接入项 exit 2 + `doc_url`，不落任何写。`/work reject` 删除是**有意**的用户可见变更，文档与 release note 必须写明，旧脚本得到 exit 2 而不是静默成功。`work.get` 仅 legacy 只读投影，新 UI 不得调用（G7/AC07 测试断言 0 次）。

### WP15-AC08 审批卡与审批中心（S3）

- **场景** Given 审批队列 9 态：`Pending → ApprovedPendingExecution → Executing → Executed / Failed / OutcomeUnknown` 与 `Pending → Denied / Expired / Invalidated`；When 两端同时决策、token 被复用、TTL 到期、页面外批量拒绝；Then 只产生一个赢家：**first-decision-wins**（同一 `decision_seq` 先落库的决策生效，与 allow/deny 取值无关；后到者返回 `E_CONFLICT{current{status, decision_seq}}`）；重复同一 `(decision_seq, decision)` 幂等；单次 token 失效；过期不可批准。
- **验证方式** `crates/kiana-interactive/tests/approval.rs::{nine_states,decision_seq_cas,first_decision_wins,same_seq_conflict,idempotent_replay,auto_review_invalidated_separate,batch_reject_only,token_single_use,ttl_fake_clock,full_payload_no_ellipsis,question_card_shape,keys_only_when_focused,approved_pending_not_executed,expired_cannot_approve}`；`cargo nextest run -p kiana-interactive -E 'test(/approval/)'`。
- **通过判据** 状态迁移与 19 定义逐条一致；同一 `decision_seq` 的并发决策只有一个成功，先到者赢（allow 先到则 allow 生效，deny 先到则 deny 生效），不存在“deny 覆盖 allow”；失败方收到 `E_CONFLICT{current{status, decision_seq}}`，并按 §6.12 投影为 `UiError` 8 字段（`state=conflict`，加 `reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`，全 snake_case；`actions[]`/`severity` 只是 `message_key` 的客户端渲染映射，不序列化、不算第 9/10 字段）；重复同一 tuple 幂等，不产生第二次状态迁移；自动复核撤回走独立 `Invalidated` 事件（客户端只消费事件，不并发写 decision）；token 复用被拒绝；TTL 边界（1/60 分钟，默认 10）用假时钟验证；完整载荷显示资源 / 动作 / TTL / 次数 / principal，不用省略号替换；批量仅 Reject 且限当前页；问题卡 1–3 问 × 2–4 选项 + `default_action` + 自由文本；`a/A/d/v/e/w/R/f` 仅在卡片聚焦时生效；`ApprovedPendingExecution` 显示“已批准，待执行”，`OutcomeUnknown` 显示未知并给出对账动作。依据：WP21 §6.9、§6.12、WP24 AC10、19 D6（first-decision-wins）。
- **负向** 无 `decision_seq` 的命令行批准被拒绝；`Expired` / `Invalidated` 不可批准；对已决审批再发不同 decision → `E_CONFLICT{current{status, decision_seq}}`，绝不覆盖，且错误面呈现 §6.12 的 `UiError` 8 字段（不得回退到旧 7 字段 camelCase：`code/messageKey/messageArgs/retryable/traceId/actions[]/severity`）；`SecretUse` 明文不落 UI / 日志；审批在断线期间过期，重连后仍不可批准。
- **兼容** 现有 4 态 `ApprovalView`（`approval_broker.rs:145`）可映射展示；19 未补齐 `decision_seq` 时按 M30 §11.2 降级，不伪造 CAS 测试通过。

### WP15-AC09 回执、证据与事实版本（S4）

- **场景** Given Receipt（12 字段）与 EvidenceManifest；When 展开回执、按层读取证据、查看事实版本与 `needs_review`；Then 每条陈述标为 fact / assumption / unverified，Partial 回执永远不渲染成完成。
- **验证方式** `crates/kiana-interactive/tests/receipt.rs::{receipt_fields,tri_state_statements,partial_never_complete}`、`evidence.rs::{content_addressed,tier_limits,capture_status,legacy_unverifiable}`、`fact.rs::{fact_versions,needs_review}`；`cargo nextest run -p kiana-interactive -E 'test(/receipt|evidence|fact/)'`。
- **通过判据** Receipt 12 字段齐全且来自账本；三态陈述各自可见；`Partial` / `Unverified` 渲染不含“完成 / done”；证据按内容寻址，读取层级 4096 / 65536 / 32 KiB 生效，响应含 Manifest 引用、哈希与只读标记；`CaptureStatus` 可见；`LegacyEvidence` 永久 `Unverifiable`；`FactVersion` 仅 Current / Historical / Unknown，`Historical` 明示不可作为当前依据；`needs_review` 有入口。
- **负向** 证据缺失 → 显示 `Missing` 句柄与下一步，不显示“空即成功”；哈希不匹配 → 拒绝显示正文；历史事实不得被当作当前事实；原始 transcript 不得冒充证据。
- **兼容** 现有 `WorkEvidence`（`subagent/work.rs:379`）可映射；S1 投影未落地时只显示现有字段并标“未接入”，不伪造 12 字段。

### WP15-AC10 验收门与三态裁决（S4）

- **场景** Given FakeGate 返回 `Passed` / `Failed` / `Unverified`；When 渲染 Verdict、GateOutcome 与 Work 生命周期；Then `Passed → Accepted`、`Failed → Rejected`、`Unverified → 保持 Submitted`；UI 不提供任何直接写 `Accepted` / `Rejected` 的入口。
- **验证方式** `crates/kiana-interactive/tests/acceptance.rs::{verdict_three,gate_outcome_five,pass_to_accepted,fail_to_rejected,unverified_stays_submitted,ttl_7d_24h_72h,manual_reconciliation,no_bare_finish}`；`cargo nextest run -p kiana-interactive -E 'test(/acceptance/)'`。
- **通过判据** 三态与五态逐项显示；`Unverified` 固定文案并保持 `Submitted`；TTL 7 天、24h / 72h 提醒、`stale_unverified` 可见；`NeedsManualReconciliation` 提供 `/work acceptance close|reconcile` 且二次确认 + 审计；`GateOutcome::Superseded`、`StaySubmitted` 不被渲染成失败或完成。
- **负向** 基础设施故障 → `Unverified`，不得自动拒绝；无 Receipt 提交 → 拒绝；缺证据的 `verify` → 拒绝，不允许跳过；TTL 到期 → `NeedsManualReconciliation`，不再可批准。
- **兼容** 现有 `verify_work` 路径不改；TUI 是只读客户端，不新增写 `Accepted` 的代码路径（spy 断言 0 次）。

### WP15-AC11 预算账本与降级（S5）

- **场景** Given `BudgetLedger` 整数 microdollars、父子配额、预留与降级；When 派工、接近上限、耗尽、用户选择 TopUp / AcceptPartial / Wait；Then 显示最紧祖先余额、15% 验证预留、降级 0–6 与预算阻断四动作。
- **验证方式** `crates/kiana-interactive/tests/budget.rs::{micro_usd_integer,tightest_ancestor,reserve_15,degradation_0_6,reservation_ttl_120s,budget_blocked_actions,exhausted_cancelled_partial}`；`cargo nextest run -p kiana-interactive -E 'test(/budget/)'`。
- **通过判据** 所有金额为整数 microdollars（无浮点输出）；`effective_remaining` 等于最紧祖先；0.5 / 0.8 告警可见；15% 预留默认不可花，只有显式动作可动；`degradation` 0–6 与终端能力 L0–L6 分开显示；reservation TTL 120 秒；`BudgetBlocked` 四动作各自可执行且可取消；耗尽时显示 `Cancelled{BudgetExhausted}` + `Partial`，不是 `Failed`。
- **负向** 超支派工被拒绝；预算未知 → `Unknown`，不显示 0；usage 不得当账单权威；UI 不做乐观扣减。
- **兼容** 现有通用 `BudgetSnapshot`（`budget.rs:265`）字段可映射；四级配额未落地时只显示现有字段并标“未接入”。

### WP15-AC12 Compile、Sub-PM、handoff、记忆与 portfolio（S5）

- **场景** Given CompileReport、Sub-PM 树、HandoffPacket、记忆候选、portfolio 快照；When 打开对应面板；Then 只显示元数据与结论，不显示 worker transcript；缺失对象显示“未接入”。
- **验证方式** `crates/kiana-interactive/tests/compile.rs`、`subpm.rs`、`handoff.rs`、`memory.rs`、`portfolio.rs`；`cargo nextest run -p kiana-interactive -E 'test(/compile|subpm|handoff|memory|portfolio/)'`。
- **通过判据** CompileReport 列出编译来源 / 被省略项 / attestation / 未知事实 / 编译版本，不展示被丢弃原文；Sub-PM 深度不超过 1，超限分页；HandoffPacket 的 **11 个数据字段**（severity/state、summary、done、not_done、risks、next_actions、unknowns、evidence、assumptions、do_nothing、source_version）是 wire 数据，`handoff.get` 按 **五段渲染**（状态/严重度、摘要、已完成未完成、风险与未知、下一步）；二者是“数据结构 vs 渲染分组”，五段不是新增的 11 个字段，也不得反推 wire 形状，缺摘要返回 `E_HANDOFF_INCOMPLETE`；记忆候选接受 / 拒绝都需确认（accept → `memory.candidate.promote`，suppress → `memory.candidate.discard`；`delete` 与 search 未接入，只显示占位）；批准的项目检查候选在正文保存规范化逻辑工作目录与验收版本，具体 Work 只注入与当前验收命令、逻辑工作目录和验收版本匹配的已审核检查（按验收条件顺序、最多六条），PM Home 保留旧规则，旧格式条目不注入具体 Work；UI 不直接落库；pin 最多 3 个且不是 focus（v3 未接入，仅占位）；portfolio 带 `watermarks`、`computed_at_ms`、`incomplete: Vec<ReadGap>`，分组不构成授权；blocked 项显示“未接入 · 阶段 · 文档链接”。
- **负向** blocked 对象不得用 mock 数据通过验收；Compile 缺数据 → `Unknown`；记忆候选不得自动写 system / facts / evidence；portfolio 某分区不可读 → `incomplete`，不显示为空。
- **兼容** 不影响 `/work list` 的旧文本；新增字段只增不删。

### WP15-AC13 键位与冲突（S2/S6）

- **场景** Given 现有 47 个 `tui.*` 与 44 个唯一 `app.*` 键位；When 注册 F2 / F4–F10 / `alt+1..9` 与工作台动作；Then 不覆盖任何现有 id，冲突时不静默劫持，每条新键都有斜杠等价物。
- **验证方式** `crates/kiana-config/tests/keybinding_conflicts.rs::{no_existing_id_overwritten,new_work_ids_present,esc_priority,user_override_degrades_to_slash}`、`crates/kiana-interactive/tests/workbench_keys.rs::keys_and_slash_equivalents`；`cargo nextest run -p kiana-config -p kiana-interactive -E 'test(/keybinding_conflicts|workbench_keys/)'`。
- **通过判据** 原有键位集合与默认 chord 不变；新增 `app.work.*` id 全部注册；无重复 chord；用户配置占用 F2/F10/Alt 时启动诊断并降级为 `/work board` 等命令；`Esc` 优先级固定为“审批卡 / 覆盖层 > 选择器 > `app.interrupt`”；`?` 同时列出键位与命令；`ctrl+t` 继续是 `app.thinking.toggle`，不被工作台抢占。
- **负向** 用户配置占用新键 → 不静默覆盖，给诊断；未知 action → 忽略 + 诊断；终端吞掉 F2/F10/Alt → 斜杠路径必须可用（pty 测试）。
- **兼容** 现有 keybindings 快照与 `app.message.dequeue` 映射全绿。

### WP15-AC14 无障碍与国际化（S6）

- **场景** Given `KIANA_A11Y=1`、`NO_COLOR=1`、色盲主题、`locale=zh`；When 遍历 Workbench / 收件箱 / 审批 / 回执；Then 线性朗读顺序为 Notifications → Footer → MainContent → Dialog → Composer，状态不只靠颜色，文案走 message id。
- **验证方式** `crates/kiana-interactive/tests/a11y_linear.rs`（线性快照）、`theme_no_color.rs`（对比度 / 可读性）、`i18n_catalog.rs`（message id 覆盖，通知正文无硬编码中文）、`crates/kiana-tui/tests/sanitizer.rs`（属性测试）；屏幕阅读器手工记录 NVDA / Orca 各一次。
- **通过判据** 线性顺序快照逐字节一致；所有状态有文本或符号编码（WCAG 1.4.1，条款原文未核实）；焦点可见、目标尺寸不小于 1 字符（1.4.10 / 4.1.3，条款原文未核实）；`NO_COLOR` 下 diff / 审批 / 验收仍可区分；每个 UI 文案有 message id，缺失时显示 key 不 panic；协议文本与 locale 无关；Work 标题 / 通知正文经 bidi 与 ANSI 清洗，不产生 OSC / DCS / CSI。
- **负向** 未知 locale → 回退 `en`；缺失 message id → 显示 key，不崩溃；标题含 bidi 控制符 → 清洗后不改变视觉顺序；`NO_COLOR` 下不得用颜色作为唯一审批风险提示。
- **兼容** 既有读屏开关、OSC 133、OSC 7501 能力保留；默认非 A11Y 模式布局不变。

### WP15-AC15 窄屏、能力探测与远程会话（S6）

- **场景** Given 120×40 / 80×24 / 60×20 / 40×15 / 200×50，以及 L0–L6 能力等级、SSH / tmux 伪终端；When 完成一次审批与一次验收任务；Then 布局按断点折叠，40×15 与 60×20 仍可完成任务。
- **验证方式** `crates/kiana-interactive/tests/layout_matrix.rs`（5 个尺寸 insta 快照）、`capability.rs`（L0–L6）、`pty_tmux.rs`（SSH / tmux / 40×15 脚本任务）；`cargo nextest run -p kiana-interactive -E 'test(/layout_matrix|capability|pty_tmux/)'`。
- **通过判据** 5 个尺寸快照一致；40×15 完成率 100%，60×20 ≥95%（脚本任务 n≥20）；40×15 只保留文本 + 键入命令，截断有显式标记；L0–L6 检测结果与能力徽标一致；SSH / tmux 下不出现花屏 / panic；任何动作都不要求鼠标；降级有一次性提示。
- **负向** 未知终端 → L0 安全模式；20×10 以下 → 可读错误，不 panic；resize 发生在模态层 → 焦点与内容不丢。
- **兼容** 默认 120×40 布局；`workbench.enabled=false`（默认）时布局与现状一致；`enabled=true & readonly=true` 只加只读徽标，不改旧快照。

### WP15-AC16 性能预算（S1–S6）

- **场景** Given 录制 fixture 与 10k 条列表；When 冷启动 attach、打开 ReturnView、120×40 连续渲染、空闲 60 秒、证据分页；Then 首屏、帧耗时、CPU、内存、事件合并都在预算内。
- **验证方式** 现有 `cargo bench --bench alt_screen_bench`、`cargo bench --bench render_churn_bench`；`crates/kiana-interactive/tests/workbench_perf.rs` 采集 attach / ReturnView / 帧耗时；CI 参考机固定并记录。
- **通过判据** attach 首帧 ≤150ms；daemon 冷启动端到端 ≤1.5s；ReturnView 首屏 TUI p95 ≤300ms（desktop ≤1s 仅对等目标，WP22 执行）；120×40 帧 p95 ≤16ms；空闲 CPU ≤5%；常驻内存增量 ≤30MB；事件合并窗口 ≤33ms；输入 pump 10ms、渲染节流 16ms（`MIN_RENDER_INTERVAL_MS`）；10k 条列表滚动无 O(n²)；32 KiB 证据页读取在预算内。
- **负向** resize 风暴 100 次无内存增长 / panic；10k 条全量替换不阻塞输入 >50ms；无新 criterion / divan 依赖（除先在 `ARCHITECTURE.md` 附录 A 登记）。
- **兼容** 关闭 workbench 时性能与现状相同；不改 `[profile.test]` 的 `debug = 0`。

### WP15-AC17 渲染安全、终端恢复与通知通道（S1/S6）

- **场景** Given 模型输出、工具输出、Work 标题、证据内容都可能含转义序列；When 渲染、触发通知、进程 panic / 收到 SIGINT；Then 不可信内容不能注入终端控制序列，终端状态可恢复，通知先落 outbox 再投递。
- **验证方式** `crates/kiana-tui/tests/render_safety.rs`（属性测试：输出不含未白名单 CSI / OSC / DCS）、`terminal_restore.rs`（panic → alt screen 关闭、光标与 termios 复位）、`crates/kiana-interactive/tests/notification_outbox.rs::{persisted_before_delivery,no_loss_on_disconnect,osc9_opt_in,throttle_shared}`。
- **通过判据** 不可信文本只允许白名单 SGR；OSC 8 链接仅在 URL 通过 scheme 校验后输出；标题 / 通知中的 `ESC ]`、bidi、C0 全部清洗；panic / Ctrl-C 后终端恢复且退出码符合既有约定；通知在投递前写入 outbox，重启后重投未投递项；OSC 9 仅在终端支持且用户开启时发送；被节流豁免的通知写审计行；审批弹窗展示期间到达的通知排队，不覆盖弹窗。
- **负向** 恶意标题 `\x1b]0;...` → 清洗；超长单行 → 按 `max_line_bytes` 截断并标记；broken pipe → 退出不 panic。
- **兼容** `render_core` 仍只由 `pending_user` 生产；既有 OSC 133 / 7501 行为不变。

### WP15-AC18 跨端对等与共享类型（S1 起持续）

- **场景** Given Desktop 由 WP22 实现、WP15 不写任何 Desktop 代码；When TUI 消费协议快照与事件；Then 两端使用同一组类型、同一组 fixture、同一份文案 catalog，TUI 不引入独有语义。
- **验证方式** `crates/kiana-session-core/tests/work_protocol.rs` 的 golden fixture 目录被 TUI 与 WP22 共同引用；`crates/kiana-interactive/tests/parity.rs` 校验视图状态 ↔ message id 单表；`cargo tree -p kiana-interactive` 中无 `tauri`；`cargo metadata` 根 workspace 无 `tauri` 依赖。
- **通过判据** 不存在第二份 ForegroundEvent 枚举；fixture 回放在 TUI 通过，并在计划中标注 WP22 复用同一路径；所有用户可见文案来自 catalog；WP15 不新增 Tauri / WebView 依赖；新增事件变体时穷尽匹配编译失败，迫使两端同步。
- **负向** 试图在 TUI 私有扩展协议字段 → 评审拒绝（`work_protocol.rs` 之外无 `serde` 派生的工作台类型）。
- **兼容** WP21 未落地前只使用 `LocalForegroundSource` + 录制 fixture，不声称跨进程能力。

### WP15-AC19 命令元数据单一真源（W1）

- **场景** Given 内建命令当前分散在 `crates/kiana-core/src/slash_commands.rs:114` 起的列表（25 项）、`crates/kiana-session/src/panel_commands.rs` 的 `PANEL_COMMANDS`、TUI 帮助与文档中；When 新增或修改命令；Then 只改一处注册表，`/help`、headless 文本、补全、文档漂移检查全部自动跟随。
- **验证方式** `crates/kiana-core/tests/command_metadata.rs::{builtin_count_is_38,ids_unique,every_command_has_policy_and_surface,docs_drift_check}`、`crates/kiana-session/tests/command_registry.rs::registry_covers_builtin_panel_and_queue`；`cargo nextest run -p kiana-core -p kiana-session -E 'test(/command_metadata|command_registry|panel_commands/)'`。
- **通过判据** `BUILTIN_SLASH_COMMANDS.len() == 38`（25 旧 + 13 新）；id 唯一且有 aliases 冲突检测；能力表覆盖 38 个内建名 ∪ `PANEL_COMMANDS`（4）∪ `{"queue"}`，每条带 `HeadlessPolicy`（Text / Host / Unsupported / Prompt）与 `surface`（tui / headless / both）；`permissions` `tasks` `work` `restore` 四个面板项由注册表生成而非手写分支；旧内建表的 CLI 命令表 serde 快照仍只有 `name/description/argumentHint` 三键且经 `kiana-json` 字节不变（这是 CLI/注册表导出契约，不是 v3 协议 wire/golden；§6.2 的 snake_case 只约束协议层）；扩展同名冲突诊断行为不变；注册表变更导致文档不一致时测试失败（漂移检查比对 `docs/wiki/user/interactive-mode.md` 的命令表）。
- **负向** 重复 id → 测试失败；未分类命令 → 测试失败，禁止默认归类；删除命令需显式列出迁移说明。
- **兼容** 现有命令名与别名不变；扩展命令（如 `/mcp`）仍优先于内建表，不因注册表化被降级。

### WP15-AC20 `/help` 两页与 headless 文本（W1）

- **场景** Given TUI 与 headless 两种入口；When 执行 `/help`；Then TUI 打开帮助对话框，默认 General 页（版本、模型、cwd、文档路径、工作台键位及其斜杠等价物），Tab 切 Commands 页（按名排序，每行 `/name  description`），Esc 关闭；40 列下描述按字符边界截断；headless `kiana -p "/help"` 打印纯文本清单、exit 0；`/help foo` 打印 `No commands match "foo"`、exit 0。
- **验证方式** `crates/kiana-interactive/tests/help_dialog.rs`（`snapshots/help_dialog__general.snap`、`__commands.snap`、`__narrow_40.snap`）、`crates/kiana-rpc-print/tests/headless_commands.rs`；`cargo nextest run -p kiana-interactive -p kiana-rpc-print -E 'test(/help_dialog|headless_commands/)'`；阈值：headless 中以 `/` 开头的行 == 内建 38 + 面板 4 = 42（测试环境无扩展；按开放问题 9，headless 不列 `/queue` 与扩展命令），TUI Commands 页 == 42 + `queue` + 已注册扩展命令数。
- **通过判据** 三份快照逐字节一致；General 页的工作台键位表与 `app.work.*` 注册一致且每个键位有斜杠等价物；headless stdout 无 ANSI、exit 0、fake provider `request_count == 0`；`/help foo` exit 0；`NO_COLOR` 下输出不变。
- **负向** 40×15 下帮助可滚动、不截断命令名；扩展命令名为 `help` → 产生冲突诊断，`/help` 仍显示内建帮助（不被劫持）；未知斜杠在 headless 走模型（Prompt），不报命令错误。
- **兼容** `kiana --help` 与 `/help` 分离；`docs/wiki/user/interactive-mode.md:141` 与 `:372` 的“没有 `/help`”必须删除；现有帮助快照更新需在 PR 中说明原因。

### WP15-AC21 headless 分发矩阵与 `/work` 读写分流（W1 + S1）

- **场景** Given 38 条内建命令 × Text / Host / Unsupported / Prompt 四类；When 在 print / headless 模式执行；Then 每类行为与退出码符合矩阵，`/work` 读子命令返回文本，写子命令明确拒绝且不产生任何状态变更。
- **验证方式** `crates/kiana-rpc-print/tests/headless_commands.rs::{dispatch_matrix,unknown_slash_still_reaches_model,panel_commands_unchanged}` 表驱动：Text → 文本 + exit 0；Host 且 host 为 `None` → exit 2；Host 且 host 提供 → 调用一次；Unsupported → 明确错误 + exit 2；Prompt → 进入模型调用；未知斜杠 → Prompt。`crates/kiana-session/tests/work_headless.rs::read_text_write_unsupported_no_mutation` 对比执行前后 `Work` 快照与 `config.jsonl` 字节。
- **通过判据** 38 条全部有矩阵用例；Text 命令 `request_count == 0`；Unsupported 不调用模型、不写盘、不改 Work；写子命令拒绝消息含“请在 TUI 或 Desktop 中操作”与命令名；退出码仅用 0 / 1 / 2。
- **负向** 传入 `/work approve X` 到 headless → exit 2，Work 仍为 `AwaitingApproval`；`--json` 只服务 CLI 单次输出，不作为多端协议。
- **兼容** 现有 `try_panel_command` 只在 `PrintOutputMode::Text` 拦截的行为保留；Json 模式按 WP13 约定不拦截。

### WP15-AC22 会话只读快照 `/status` `/cost` `/usage` `/context`（W2）

- **场景** Given 已选模型、会话 id、cwd、权限模式、global/project 两个配置文件、两个模型的 usage；When 在 TUI 与 `--json` 下执行四个命令；Then 字段、键序与数值口径稳定，未知不显示为 0。另 Given 未选模型、空会话、`tokens: None`、`context_window: 0` 四种退化输入。
- **验证方式** `crates/kiana-session/tests/readonly_status.rs::{status_keys_exact,cost_matches_usage_totals,cost_empty_session,usage_buckets_match_session_stats,usage_zero_hit_rate,context_usage_variants}`、`crates/kiana-interactive/tests/status_dialog.rs`（默认 / usage 快照）；`cargo nextest run -p kiana-session -p kiana-interactive -E 'test(/readonly_status|status_dialog/)'`。
- **通过判据** `/status` 顶层键顺序恰为 `["version","model","provider","sessionId","cwd","permissionMode","configFiles"]`，`sessionId == session.session_id()`，`configFiles` 至少含 global 与 project，连续两次输出字节相同（无时间戳）；`/cost` 的 `{"totalCostUsd","breakdown":[{"key","cost","tokens"}]}` 与 `get_usage_cost_breakdown` 求和水差 <1e-9，`1.0` 写成 `1`、NaN → JSON `null` / 文本 `unknown`；`/usage` 键固定 `["input","output","cacheRead","cacheWrite","total","cacheHitRate","contextPercent"]`，分桶与 `SessionStatsTokens` 逐字段相等，命中率匹配 `^\d{1,3}%$` 或 `^n/a$`；`/context` 键 `["tokens","contextWindow","percent","remaining","messageCount","toolResultCount"]`，剩余 = `window - tokens`。
- **负向** 未选模型 → `model: null`、`provider: null`、exit 0；无会话文件 → `configFiles` 仍列路径且不出现 `sessionFile`；`tokens:None` → 输出 `unknown` 且不得含 `0%`；`context_window:0` → `percent:null`，不 panic；空会话 → `$0.00`、breakdown 为空、命中率 `n/a`。
- **兼容** 四个命令的文本与 `--json` 形状保持现状，全部经 `kiana-json`；`request_count == 0` 且无写盘；`/session` 的成本与 context 数字同源不变；Work 真值只在 `/work status` 与 statusLine 的 `work` 段，不注入这四个命令。`sessionId`/`configFiles`/`permissionMode`/`cacheRead`/`contextWindow`/`totalCostUsd` 等 camelCase 键属 CLI `--json`/文本的既有导出契约（WP13），不是 v3 协议 wire，WP21 §6.2 的 snake_case 不适用于此；本 AC 为兼容不改键。

### WP15-AC23 `/doctor --json`（W3）

- **场景** Given 健康配置、临时 HOME 下损坏的 `settings.json`、宿主未实现 hook；When 执行 `/doctor`、`/doctor --json`、`kiana doctor --json`、`/doctor --bogus`；Then 结构与退出码稳定，两条 `--json` 路径字节相同。
- **验证方式** `crates/kiana-coding-agent/tests/doctor_json.rs::json_matches_cli`、`crates/kiana-rpc-print/tests/headless_commands.rs::doctor_via_host_hook`；`cargo nextest run -p kiana-coding-agent -p kiana-rpc-print -E 'test(/doctor|headless_commands/)'`。
- **通过判据** `kiana -p "/doctor --json"` 与 `kiana doctor --json` stdout 字节相等；顶层键 `["status","checks"]`，每项 `["id","status","message","fixHint"]`，`status ∈ ok|warn|fail`；健康 → exit 0，含 FAIL → exit 1，host 为 `None` → exit 2；新增 `work_protocol_fixture` 检查项（校验 golden fixture 可加载）追加在末尾；输出无密钥、无绝对家目录。
- **负向** `settings.json` 损坏 → 至少一条 FAIL、exit 1、指出文件与错误类别；`/doctor --bogus` 打印 usage 到 stderr、exit 1；宿主 hook 返回 `None` → 按 Unsupported exit 2，不得静默成功；扩展检查超时 → 该 check 标 `timeout`，其余照常。
- **兼容** 不带 `--json` 的 `kiana doctor` 文本段落布局与现有 golden 不变；新增检查项只追加不重排。

### WP15-AC24 `/autocompact`（W3）

- **场景** Given 默认设置；When `/autocompact`、`/autocompact off`、`/autocompact on`、`/autocompact bogus`；Then 默认打印 `auto-compact: on`，off 落盘 `compaction.enabled=false` 且 footer 的 `(auto)` 消失，on 恢复，bogus exit 1 且文件字节不变。
- **验证方式** `crates/kiana-interactive/tests/autocompact_command.rs::toggle_roundtrip`、`crates/kiana-session/tests/readonly_status.rs::autocompact_state`；执行前后对设置文件做 sha256 与 `kiana-json` 对象 diff；`cargo nextest run -p kiana-interactive -p kiana-session -E 'test(/autocompact|readonly_status/)'`。
- **通过判据** off 前后解析对象只差 `compaction.enabled` 一个键（经 `kiana-json`，原子写入）；`session.auto_compaction_enabled() == false`；footer 快照 `footer__no_auto.snap` 一致；bogus exit 1、错误信息含合法取值、sha256 不变；`request_count == 0`。
- **负向** 设置只读（chmod 444）→ 报错、内存状态不变、不 panic；磁盘上是半截 `settings.json`（模拟 `kill -9`）→ `/autocompact on` 报错且文件字节不变，不得把损坏文件当空配置覆盖；并发写 → `settings_conflict`，不覆盖他人写。
- **兼容** 缺 `compaction.enabled` 的旧 settings 读取为 `true`（`crates/kiana-config/src/settings/mod.rs:2166` 回退 `defaults.rs:185-189`）；参数集合与现有行为一致；写盘只经 `with_lock_atomic`，不改共享写语义。

### WP15-AC25 `/init` 与 `/review`（W4）

- **场景** Given 空临时仓库 + fake provider；When `/init`；Then 请求 prompt 含 `AGENTS.md` 与 `AGENTS.override.md` 的优先级、需覆盖章节（命令/架构/约定），命令本身不写文件。Given 已有 `AGENTS.md` → prompt 变为“改进现有文件”，不出现“覆盖/重新创建”。Given `/init 关注测试` → `$ARGUMENTS` 展开为 `关注测试`。Given `/review 123` → prompt 含 `gh pr view 123`、`gh pr diff 123` 与固定审查输出格式；`/review` → 含 `gh pr list`；print 模式照常提交（`request_count == 1`）。
- **验证方式** `crates/kiana-interactive/tests/prompt_commands.rs::{init_prompt_shape,init_prompt_existing_file,init_prompt_arguments,review_prompt_shape,review_prompt_no_args}`，抓取 fake provider 请求体做 insta 快照；`cargo nextest run -p kiana-interactive -E 'test(/prompt_commands/)'`。
- **通过判据** 五份快照逐字节一致；空仓库与已有文件两次 prompt 的 sha256 不同；prompt 中出现 `AGENTS.md` 且**不**出现 `create CLAUDE.md`；`/init` 执行前后 `git status --porcelain` 为空；请求中不含未替换的 `$ARGUMENTS`；`gh` 不可用分支文本含 `git diff`。
- **负向** cwd 只读 → prompt 型命令仍成功（后续工具写盘失败由模型处理），不 panic；`/review 12 34` 的参数原样进入 `$ARGUMENTS`，不做 shell 拼接；参数含引号不改变 prompt 结构快照。
- **兼容** 两个命令仍是 `Prompt` 策略，非交互模式不被 `Unsupported` 拦截（AC21）；参数替换沿用 `substitute.rs`，模板加载走现有 `PromptTemplate` 表，不新增实现。

### WP15-AC26 四个只读面板 `/agents` `/skills` `/hooks` `/mcp`（W5）

- **场景** Given 2 个 agent、2 个 skill、1 个 hook、2 个 MCP server 的 fixtures，以及空目录；When 分别打开四个面板；Then 每项显示来源与诊断，空态一行说明，`/mcp` 在扩展已注册时仍走扩展命令。
- **验证方式** `crates/kiana-interactive/tests/{agents_dialog,skills_dialog,hooks_dialog,mcp_panel}.rs`（4 个内容快照 + 4 个空态快照）、`mcp_priority.rs`（扩展已注册 / 未注册两条路径）、`components_mcp_dialog.rs`；`cargo nextest run -p kiana-interactive -E 'test(/agents_dialog|skills_dialog|hooks_dialog|mcp_panel|mcp_priority|components_mcp_dialog/)'`。
- **通过判据** agent 显示 name / source / model / tools；skill 显示 name / source / enabled；hook 显示 event / matcher / command；MCP 显示 server / transport / status / tool 数；空态为一行 `No ... found`，不画空框；扩展已注册时 `/mcp` 不弹 fallback 面板；`/mcp nosuch` 在 TUI 显示错误、不崩溃；fallback 面板只读，`write_mcp_server_enabled` 调用次数为 0；headless `/mcp` **不进能力表**——扩展已注册走扩展，未注册时与现在一致作为普通 prompt 发送（`request_count == 1`），不得按 `Unsupported` 拦截成 exit 2。
- **负向** skill 目录不可读 → 一行错误 + 其余项照常；未知 transport → 原文显示并标 `unknown`；无配置文件 → 空态不报错；扩展注册表损坏 → 面板仍列配置项并附诊断。
- **兼容** print 模式不因新面板改变；`/agents` 只读列表不承担派工（派工在 S5 的 `/agents` 扩展中单独实现）。

### WP15-AC27 队列批量出队（W6）

- **场景** Given 流式中队列 = [steer A, steer B, follow_up C]，编辑器已有 `D`；When 按 `app.message.dequeue`；Then 编辑器文本 == `A\n\nB\n\nC\n\nD`，光标在 `C` 末尾（队列块与已有文本之间），三个队列清空。Given 队列消息含 1 张图片 + 1 个折叠粘贴；Then 编辑器出现 `[Image #1]` 与 `[paste #n ...]`，提交时 `PromptOptions.images` 与展开文本逐字节还原。Given compaction 队列 2 条 → 按原 mode 顺序进入编辑器并被清空。
- **验证方式** `crates/kiana-interactive/tests/queue_restore.rs::{pop_all_orders_and_positions_cursor,empty_queue_is_noop,double_pop_does_not_overwrite,attachments_roundtrip,compaction_queue_drained}`；复用 `render.rs:1772` 的 `restore_queued_messages_to_editor`；`cargo nextest run -p kiana-interactive -E 'test(/queue_restore/)'`。
- **通过判据** 文本逐字节等于 `"A\n\nB\n\nC\n\nD"`；光标偏移精确为 7（0-based char，`C` 之后、`\n\nD` 之前）；`queued_user_messages()` 连续两次为空；提交文本 sha256 与期望串一致且只发一条，顺序 A→B→C→D；`ImageContent.data` 字符串相等、`expanded_text` 逐字节相等；`compaction_queued_messages.is_empty()` 且 `flush_compaction_queue` 为 no-op。
- **负向** 队列消息在出队前已被投递 → 出队条数少于预期，不重复投递；连按两次 → 第二次返回 0，不覆盖编辑器；`edit_queued_user_message` 返回 `Ok(false)` → 显示 `queue.expired`，不 panic；图片 base64 非法 → warning + 保留 marker，不丢整条。
- **兼容** `restore_queued_messages_to_editor` 的 `abort=true` 仍触发 `session.abort()`；`QueuedUserMessage` 新增字段只作内部类型，不上 RPC/磁盘；`session_queue.rs` 现有测试全绿。

### WP15-AC28 粘贴配置与持久化（W7）

- **场景** Given 无 `ui.paste`；Then 10 行 / 1000 字符阈值（与现状一致）。Given `maxLines=3` 粘贴 4 行 → 折叠并插入 marker；`enabled=false` → 全量插入、无 marker；`maxLines=0` 或负数 → 按 1 处理并给配置诊断。Given 折叠粘贴后新建 store 实例（模拟重启）展开 → 得到逐字节原文（含末尾换行）；相同内容两次粘贴共享文件。Given 文件被删除 / 内容被截断 / 目录只剩 `<hash>.txt.tmp`（模拟 `kill -9`）→ marker 原样保留、warning 计 1，`.tmp` 不得被当作原文。Given `cleanup_old_pastes(now-7d)` → 只删 mtime 早于阈值的匹配文件，符号链接不跟随。
- **验证方式** `crates/kiana-tui/tests/editor_paste.rs::{paste_collapse_thresholds,collapse_disabled,invalid_threshold_clamped}`、`paste_store.rs::{persist_across_instances,file_mode_0600,missing_file_degrades,stray_tmp_never_read,write_is_atomic_rename,cleanup_respects_cutoff}`；`editor/mod.rs:2528` 的硬编码阈值改为读配置但默认值相同；`cargo nextest run -p kiana-tui -E 'test(/editor_paste|paste_store/)'`。
- **通过判据** marker 匹配 `^\[paste #\d+ (\+(\d+) lines|(\d+) chars)\]$`；文件名匹配 `^[0-9a-f]{16}\.txt$`、权限 `mode() & 0o777 == 0o600`（`umask` 非 0600 时仍强制）；原文 sha256 相等；写入为“临时文件 + rename”，中断后 `read("<hash>.txt")` 返回 NotFound 而非 `.tmp` 内容；启动清理超过 1 天的 `.tmp`；默认用例输出与改动前逐字节相同（**不得更新旧快照**，以现有 `crates/kiana-tui/tests/editor.rs` 作兼容断言）；`maxLines=0` 诊断含 `ui.paste.maxLines`。
- **负向** `maxChars` 极大 → 用 `u64` 饱和或 `f64` 比较，不 panic / 不溢出；目录不可写 → 退化为内存 store（当前会话可用）并给一条 warning，不阻止粘贴；内容含路径分隔符 → 不进入文件名（文件名只由 sha256 决定）；并发相同内容 → 一个文件，无冲突。
- **兼容** 旧 settings 无 `ui.paste` 时行为与现版本完全一致；marker 文本格式、`expand_paste_markers`、`paste_counter` 编号规则不变；键名最终以 WP01 schema 为准，本计划只读 `settings_snapshot()`。

### WP15-AC29 图片附件（W8）

- **场景** Given fake `ClipboardSource` 返回 1x1 PNG；When Ctrl+V；Then 编辑器插入 `[Image #1]`（不插入文件路径），内联渲染走 `showImages`；提交时 `PromptOptions.images` 长度 1、`mime_type == "image/png"`、`data` base64 解码后等于原字节。Given 提交前删除 `[Image #1]` → images 为空；`images.blockImages=true` → 错误提示且不插入 marker；`images.autoResize=false` 且超限 → 拒绝并提示大小。
- **验证方式** `crates/kiana-interactive/tests/image_attachment.rs::{image_becomes_attachment,marker_removal_drops_image,block_images_setting,oversize_without_resize}`；`cargo nextest run -p kiana-interactive -E 'test(/image_attachment/)'`。
- **通过判据** 捕获的 `PromptOptions.images` 字段精确断言（`data` / `mime_type`）；base64 解码字节相等；marker 匹配 `^\[Image #\d+\]$`；多图顺序与插入顺序一致；`temp_dir` 中不再出现 `kiana-clipboard-*` 新文件（改动前后目录快照对比）；日志与错误不出现 base64 或原始字节。
- **负向** 未知 mime → 回退文本粘贴路径或明确错误，不崩溃；剪贴板读取超时 → 错误提示，编辑器不变；文件不存在 / 不可读 → 明确错误；图片解码失败 → 拒绝并保留编辑器内容。
- **兼容** 文本粘贴、文件路径粘贴、`format_file_path_paste` 现有测试全绿；`normalize_prompt_images`（`commands.rs:168`）行为不变；`PromptOptions.images` 不新增旁路字段。

### WP15-AC30 diff 渲染（W9）

- **场景** Given 统一 diff fixture（增/删/上下文/超长行/二进制/未知语言/畸形 hunk/无结尾换行）；When 默认设置；Then 输出与改动前逐字节相同。Given `diff.syntaxHighlight=true` → 按语言分词着色，颜色取自当前主题；`diff.wordLevel=true` → 同一行内变更词单独加样式；`diff.contextLines=2` → 每组只保留 2 行上下文，`...` 省略行保留。
- **验证方式** `crates/kiana-ui-kit/tests/diff_golden.rs::{default_matches_legacy,syntax_highlight,word_level,context_lines}`；**同时**跑 `cargo nextest run -p kiana-ui-kit -E 'test(/^diff/)'` 确保旧测试零失败；`cargo nextest run -p kiana-ui-kit -E 'test(/diff_golden/)'`。
- **通过判据** `default_matches_legacy` 与旧 `render_diff` 输出字节相等（旧实现冻结成 helper 或保留旧快照）；另外 3 个快照逐字节一致；`contextLines` 用例断言省略行数为预期值；默认 `syntaxHighlight=false`、`wordLevel=false`、`contextLines=3`、`showLineNumbers=true`。
- **负向** 畸形 hunk 头 → 按纯文本渲染；二进制 → 一行 `Binary file`，不倾倒字节；无结尾换行 → 不 panic；超过 `limits.diff_bytes` → 分页并标注总行数。
- **兼容** `crates/kiana-interactive` 中调用 `render_diff` 的现有 golden 不变（默认开关全关）；无 truecolor / `NO_COLOR` 时用符号与文本编码增删，不只用颜色；不改 `[profile.test]`。

### WP15-AC31 `/theme` 预览、应用与回滚（W10）

- **场景** Given 内置 `dark`/`light`/`system` 加一个 `themePaths` 自定义主题；When `/theme`；Then 列表 4 项并标来源（builtin/custom），进入后不写盘。方向键移动 → diff/markdown/工具输出三块样例即时换色；Enter → 只写 `theme` 一个键，退出后保持；Esc → 回到进入前主题，文件 sha256 不变；`/theme nosuch` → exit 1/TUI 错误，主题不变；配置 `theme` 为不存在值 → 启动回退 `system` 并 warning（保持 `resolve_theme_setting` 现有行为）。
- **验证方式** `crates/kiana-theme/tests/theme_command.rs::resolve_and_apply`、`crates/kiana-interactive/tests/theme_dialog.rs::preview_apply_cancel`；`cargo nextest run -p kiana-theme -E 'test(/theme_command/)'`、`cargo nextest run -p kiana-interactive -E 'test(/theme_dialog/)'`；三份快照（进入/预览/保存后）+ 设置文件 diff。
- **通过判据** 三份快照逐字节一致；保存后设置 diff 只含 `theme` 键且经 `with_lock_atomic` 写一次；Esc 用例 sha256 不变；`themePaths` 自定义主题可列出并应用；缺 token 的自定义主题按默认色板继承（快照）。
- **负向** 设置文件被锁定 → 报错并回滚内存主题；候选主题缺必填字段 → 拒绝加载，保留当前主题；不可读 `themePaths` → 自定义项处显示诊断，不 panic。
- **兼容** `crates/kiana-theme/tests/theme_picker.rs`、`crates/kiana-interactive/tests/components_small_selectors.rs` 全绿，`ThemeSelectorComponent` 接活后原测试不改；`ctrl+t` 保持 `app.thinking.toggle`（`keybindings/mod.rs:269-270`），预览内切语法高亮改用独立键（见开放问题，不得全局抢占），tree filter 的 `ctrl+t` 语义不变；`NO_COLOR` 下不应用主题色但不报错，增删/状态仍用符号编码（与 AC18 一致）。

### WP15-AC32 statusLine 与 terminalTitle（W11）

- **场景** Given 无 `statusLine`；Then footer 与现状逐字节相同（不显示状态栏）。Given `type:"items"`，`items:["model","git-branch","context-used"]`；Then 按序显示；git 不可用则该项隐藏；`context-used` 来自 `ContextUsage`。Given `type:"command"`；Then stdin 收到 JSON（键 `model/provider/cwd/sessionId/contextUsedPercent`，`kiana-json` 键序），stdout 前 3 个非空行显示。Given 命令 sleep 10s 且 `timeoutMs=200`；Then 约 200ms 被杀，保留上一帧，不阻塞 UI 线程。Given 命令 exit 1；Then 保留上一帧，不显示错误堆栈。Given 未受信 workspace（`ProjectTrustStore::get(cwd) != Some(true)`）；Then 命令不执行，显示一次性禁用提示。Given `terminalTitle.template="{app} · {model}"`；Then 按模板展开；未配置时与现状字符串相同。
- **验证方式** `crates/kiana-interactive/tests/status_line.rs::{items_render_in_order,command_stdin_json,command_timeout_keeps_last_frame,command_failure_keeps_last_frame,untrusted_workspace_does_not_execute,terminal_title_template}`；`cargo nextest run -p kiana-interactive -E 'test(/status_line/)'`；footer 三份快照（none/items/command）。
- **通过判据** 临时 shell 脚本把 stdin 写入文件，测试解析 JSON 断言键集合精确相等且键序等于 `kiana-json` 输出；超时用例 `elapsed < 2s` 且上一帧仍在；footer 快照逐字节一致；未受信用例断言脚本输出文件不存在。
- **负向** `type:"command"` 但 `command=""` → 不执行并给配置诊断；命令不存在 → 空状态栏不 panic；`timeoutMs` 越界 → 钳制到 `[100,30000]` 并诊断。
- **兼容** 默认 `type:"none"` 时 footer、终端标题与现状一致（`update_terminal_title` 现有快照通过）；`statusLine.refreshIntervalMs` 不影响非命令模式；workbench 启用时可在 statusLine 增加 Work 真值条目（`Submitted`/`Accepted`/`Unverified`/预算/未知，来自账本与验收门，绝不显示模型自述 done），但默认与关闭 workbench 时布局和字节不变。

### WP15-AC33 对象 × 阶段矩阵（S1–S6；覆盖 M30 P01–P18 与 M31 P01–P19）

- **场景** Given 模块 30 §9.1 的 P01–P18（TUI 能力表）与模块 31 §9.1 的 P01–P19（桌面对象表）共 37 个 ID，以及六套阶段编号（M30 S1–S6、M31 S1–S7、WP22 S0–S10、WP23 S1–S16、WP24 S1–S13、WP15 S1–S6）；When 打开任一对象或逐阶段放量；Then TUI 侧每一行只有两种状态：`已接入 + WP15 AC 编号`，或 `未接入 + 阶段 + docUrl`；不存在第三种状态、空单元格或 TODO。
- **口径** “已接入”指 WP15 有计划入口与 AC；上游读模型未落地时按该 AC 的 blocked 分支显示“未接入 · 阶段 · 文档链接”，既不伪造数据，也不改变矩阵状态（矩阵描述计划覆盖，不描述后端就绪）。Desktop 列只作指针：`same`/`desktop-enhanced` 指向对应 M30 行，`desktop-only` 指向 WP22/WP23 与阶段/文档；**不复制 WP22/WP23 的 AC 编号**，避免第二真源。
- **ID 命名空间** 两张表的 P-ID 各自从 P01 起且语义不同（M30-P02 = 会话/时间线，M31-P02 = PM 决策）；矩阵、脚本与测试一律带 `M30-`/`M31-` 前缀，禁止裸 P-ID 比对。**上游订正**：M30 §9.1 自称“对等结论唯一来源（ID 固定 P01–P18，模块 31 §9.1 只引用）”，M31 §9.1 又称“行 ID（P01–P19）是两端共享清单的唯一定义”，两处对 P-ID 的定义互相冲突；本矩阵按两表各自登记，不假设同号同义，待 M30/M31 统一（本计划不改 M30/M31）。

| ID | 能力（M30 §9.1） | TUI 入口 | 阶段 | TUI 状态 |
|---|---|---|---|---|
| M30-P01 | Work 头与四层状态 | 顶部状态带 + `/work status` | S1 | 已接入 AC01/AC02 |
| M30-P02 | 会话/时间线 | 主区线性时间线（现有路径） | S2 | 已接入 AC03（空/错态）；时间线本体不新增语义 |
| M30-P03 | 收件箱/ReturnView | F4 列表 + 返回卡 | S2 | 已接入 AC05/AC06 |
| M30-P04 | 审批卡与审批中心 | 覆盖层 F5 | S3 | 已接入 AC08 |
| M30-P05 | 完整绑定与改参 | 全屏文本 v/e，16 字段 | S3 | 已接入 AC08 |
| M30-P06 | 证据与分层读取 | 4K/64K/32K 分层只读 | S4 | 已接入 AC09 |
| M30-P07 | 事实与 needs_review | 列表 + 版本历史 | S4 | 已接入 AC09 |
| M30-P08 | 验收三态与 GateOutcome | 固定词汇 + 底部三键 | S4 | 已接入 AC10 |
| M30-P09 | 预算与账本 | 一行 + 分项，四动作 | S5 | 已接入 AC11 |
| M30-P10 | CompileReport | 元数据列表 | S5 | 已接入 AC12（后端 blocked 时按 AC12 显示未接入） |
| M30-P11 | Sub-PM 树 | 可折叠一层 | S5 | 已接入 AC12 |
| M30-P12 | 记忆候选 | F10 / 收件箱 | S5 | 已接入 AC12/AC36 |
| M30-P13 | handoff 一分钟视图 | 五段 + 全字段 | S5 | 已接入 AC12 |
| M30-P14 | 通知投递与 ack | 终端内 + OSC 9（可选） | S6 | 已接入 AC06/AC17 |
| M30-P15 | 多端 focus lease | 显式接管，服务端 epoch | S6 | 已接入 AC05 |
| M30-P16 | 计划/合同结构化审阅 | 计划卡 + CAS 按钮 | S4 | plan 已接入 AC34；contract 未接入 · S4 · WP21 §6.8 |
| M30-P17 | 桌面窗口/富媒体/多栏 | 无（desktop-only） | S6 | 未接入 · S6 · 模块 31 §9.1 |
| M30-P18 | 替代屏工作台与终端降级 | F2 alt screen、L0–L6 | S6 | 已接入 AC15/AC17 |

| ID | 对象（M31 §9.1） | M31 判定 | TUI 落点 | TUI 状态 |
|---|---|---|---|---|
| M31-P01 | 四层完成状态 | same | M30-P01 | 已接入 AC01/AC02 |
| M31-P02 | PM 决策 | same | `/work decisions` + 决策卡 | 已接入 AC34 |
| M31-P03 | 回执 | same | M30-P06 | 已接入 AC09 |
| M31-P04 | 证据句柄 | desktop-enhanced | M30-P06 文本基线 | 已接入 AC09 |
| M31-P05 | 事实与 needs_review | same | M30-P07 | 已接入 AC09 |
| M31-P06 | 验收三态 | same | M30-P08 | 已接入 AC10 |
| M31-P07 | 收件箱 | same | M30-P03 | 已接入 AC06 |
| M31-P08 | ReturnView | same | M30-P03 | 已接入 AC05/AC36 |
| M31-P09 | 交接包 | same | M30-P13 | 已接入 AC12 |
| M31-P10 | 审批卡 | same | M30-P04/P05 | 已接入 AC08 |
| M31-P11 | 记忆候选 | same | M30-P12 | 已接入 AC36 |
| M31-P12 | 预算账本 | desktop-enhanced | M30-P09 | 已接入 AC11 |
| M31-P13 | CompileReport | same | M30-P10 | 已接入 AC12 |
| M31-P14 | Sub-PM 树 | same | M30-P11 | 已接入 AC12 |
| M31-P15 | 通知 | desktop-enhanced | M30-P14 | 已接入 AC06/AC17 |
| M31-P16 | 迷你浮窗/托盘/热键 | desktop-only | 无 | 未接入 · S6 · 模块 31 §9.1 |
| M31-P17 | 富媒体预览 | desktop-only | 文本等价 M30-P06 | 未接入 · S6 · 模块 31 §9.1 |
| M31-P18 | alt-screen 紧凑工作台 | tui-only | M30-P18 | 已接入 AC15/AC17 |
| M31-P19 | 焦点租约与接管 | same | M30-P15 | 已接入 AC05 |

**阶段编号对照（六套编号的唯一对照表）**

| 编号集 | 与 M30 S1–S6 的对照 | 备注 |
|---|---|---|
| M30 S1–S6 | 基准 | S1 协议/只读快照；S2 IA/收件箱/ReturnView；S3 审批；S4 回执/证据/事实/验收；S5 预算/Compile/Sub-PM/handoff/记忆/组合；S6 多端 lease/a11y/窄屏/通知 |
| M31 S1–S7 | S1→M30 S1；S2→M30 S2–S4（按写入对象拆）；S3→M30 S2–S5；S4→M30 S2/S5/S6；S5→M30 S6；S6 桌面增强→无 M30 对等（desktop-only）；S7 质量与发布→横切 | 模块 31 的“写通路”跨多个对象阶段，不能整体映射到单个 M30 阶段 |
| WP22 S0–S10 | S0→M30 S1 之前；S1→基建；S2→M30 S1–S2；S3→M30 S4–S5 只读；S4→M30 S3 + S4 写；S5→M30 S2；S6→M30 S4；S7→M30 S6；S8→M30 S6；S9–S10→横切 | 桌面 shell/打包不与 M30 阶段一一对应 |
| WP23 S1–S16 | S1/S4→基建；S2/S3→M30 S1；S5→M30 S1–S2；S6→M30 S4–S5；S7→M30 S2/S4；S8→M30 S4；S9→M30 S3；S10→M30 S2/S6；S11→M30 S5；S12→M30 S6；S13/S14→横切；S15→M31 S6；S16→M31 S7 | 仅映射，不改 WP23 |
| WP24 S1–S13 | S1→M30 S1 读侧；S2→M30 S1；S3→M30 S2；S4→M30 S3；S5→M30 S4–S5；S6→M30 S6；S7–S11→横切（workspace 写侧属 M30 S5、审计对象属 M30 S6）；S12→M31 S5–S7；S13→横切 | 仅映射，不改 WP24 |
| WP15 S1–S6 | 与 M30 S1–S6 一一对应；W1–W11 为工程层横切 | 见“任务切片” |

- **上游订正（不改 WP24/WP23）** WP24 AC52 的“逐阶段打开 S2-S6 开关”与 WP24 S12 依赖里的“S2-S6”都指**模块 30 的 S2–S6**（workbench 阶段开关），不是 WP24 自己的切片；WP24 应改为 `M30 S2–S6`。WP23 S2 的 `manifest.operations[]` 含 `contract.approve/clarify`，与 WP21 §6.8 的 31 名闭集冲突；WP21 增名之前按未接入登记，不得实现。
- **验证方式** `crates/kiana-interactive/tests/work_entry_matrix.rs::{all_m30_p_ids_present,all_m31_p_ids_present,no_third_state,unconnected_has_phase_and_doc,tui_cells_have_wp15_ac,desktop_pointer_resolves,stage_numbers_in_allowed_sets,wp24_ac52_means_m30}`、`scripts/check_work_entry_matrix.py --plan wp15 --manifest protocol/manifest.json`；`cargo nextest run -p kiana-interactive -E 'test(/work_entry_matrix/)'`。
- **通过判据** 37/37 行齐；`已接入` 的 AC 编号在本文档中真实存在；`未接入` 的 phase ∈ {S1…S6} 且 doc_url 非空并能解析到 WP21/WP22/WP23/M30/M31 之一；M30 18 行与 M31 19 行分别计数；矩阵只增不改，删行必须在 PR 说明理由。
- **负向** 空单元格、缺 phase/doc、重复 ID（含跨表裸 P-ID 冲突）、把 desktop-only 行标成“已接入”、矩阵脚本读不到 manifest → 均失败。
- **兼容** 矩阵与脚本只读计划与 manifest，不启动 TUI、不写盘；`workbench.enabled=false` 时既有输出不变。

### WP15-AC34 PM 决策、计划 frontier/diff 与合同（S2/S4）

- **场景** Given `DecisionNode` 的 `DecisionState` 7 值（Proposed/Ready/Executing/Done/NeedsReview/Superseded/Abandoned）、`PlanView/PlanNodeView/ProgressView`、`PlanDelta`、`ClarificationRequest/ContractApproval/ContractDrift`；When `/work decisions`、`/work plan diff|approve|reject|force-accept`、`/work contract clarify|approve|change`；Then 决策只读展示（`decisions.list`），**决策 ≠ 执行**：`Done` 只表示该决策已定，不得把 Run/receipt/acceptance 渲染为完成；计划 frontier 显示 `graph_rev+graph_hash`；diff 用 `from_revision/to_revision`，超 `diff_bytes` 截断并给摘要；approve/reject/force-accept/change_goal 只走 `work.command` 并带 `expected_graph_rev+graph_hash`，过期返回 `E_CONFLICT{current}`；合同族在 v3 无 `contract.*` 名，整族登记为“未接入 · S4 · 文档链接”，不显示可点批准。
- **验证方式** `crates/kiana-interactive/tests/decisions.rs::{seven_states,decision_not_execution,decisions_read_only}`、`plan.rs::{frontier_fields,diff_truncation,graph_cas_conflict,force_accept_confirm,change_goal}`、`contract.rs::{unconnected_has_phase_and_doc,no_fake_buttons}`；`cargo nextest run -p kiana-interactive -E 'test(/decisions|plan|contract/)'`。
- **通过判据** 7 值逐项渲染且大小写精确；`Done` 场景的四层快照与 AC02 一致、无“完成”字样；frontier 每节点含 `graph_rev`/`graph_hash`；diff 截断给出 `diff_bytes` 与摘要；CAS 失败显示 `current`；`force_accept`/`change_goal` 二次确认并写审计；合同族 3 个子命令均无 wire 名、无假按钮、显示阶段与 docUrl。
- **负向** 缺 `graph_hash` 的计划写 → 本地拒绝；决策列表出现“编辑/改写 PM 文本”入口 → 失败（只允许查看、引用到输入框、改道）；合同未接入时点击 → 只显示说明，不发请求。
- **兼容** `workbench.enabled=false` 时无决策/计划面板；现有 `/work status` 文本不变；不新增协议类型，读模型字段来自 WP21 §6.7。

### WP15-AC35 治理对象与扩展族未接入登记（S3/S5/S6）

- **场景** Given 模块 30 §7.1 扩展族与 D3A 治理对象：Profile、Scheduler、Workspace（revision/lease/writer token）、Integration（CompositeRecord/IntegrationOutcome）、Recovery/DeadLetter、Egress/Trust（EgressVerdict/RuleOfTwo/TrustLabel）、Audit（AuditEvent/AuditQuery/VerifyReport/ReplayPlan）、Model（ModelFingerprint/FitDecision）、Connector（ConnectorInstallation/EffectJournalEntry）、Grants（GrantEnvelope/StandingGrant）、WorkScopeHeader/ViewerAccess、Portfolio；When 打开对应面板或执行子命令；Then 每项只有两种展示：由真实分区支撑的只读（`portfolio.list`；审计单条经 `detail.read{kind:"audit"}`），或“未接入 · 阶段 · 文档链接”；禁止 mock、假按钮、估算值。
- **验证方式** `crates/kiana-interactive/tests/governance.rs::{every_d3a_object_registered,unconnected_has_phase_and_doc,no_fake_buttons,portfolio_readonly,audit_detail_read_only,no_secret_values}`、`scripts/check_work_entry_matrix.py --plan wp15 --governance`；`cargo nextest run -p kiana-interactive -E 'test(/governance/)'`。
- **通过判据** 12 项逐一有登记：Profile→未接入 S6；Scheduler→未接入 S6（`run-now/accept/abandon` 不提供，见 AC07）；Workspace→未接入 S5；Integration→未接入 S6；Recovery/DeadLetter→未接入 S5（WP21 §6.12 的九动作不暴露）；Egress/Trust→未接入 S6（D3A 计划独立面板；v1 只允许审批卡风险段内嵌 TrustLabel，不另造分区）；Audit→仅 `detail.read kind=audit` 单条只读，query/verify/replay 未接入 S6；Model→未接入 S6（不显示分数/星级/排名，Unknown fail-closed）；Connector→未接入 S6（凭证值永不显示）；Grants→仅 `approval.revoke_grant`，列表未接入 S3；WorkScopeHeader/ViewerAccess→未接入 S6（v1 单主体）；Portfolio→`portfolio.list` 只读，关系不产生授权。
- **负向** 无分区却渲染数据、未接入项可点击、后端错误显示为空成功（必须是 `ReadGap`）、显示 secret/绝对路径、Portfolio 关系被当作 grant → 失败。
- **兼容** 未接入面板不改变 `workbench.enabled=false` 输出；不新增设置键；不因治理面板引入后台轮询（只在打开时读一次 + 订阅事件）。

### WP15-AC36 记忆候选与 ReturnView 四段（S2/S5）

- **场景** Given `MemoryCandidate`（只是候选，不是记忆；状态含 `Quarantined`）与 `ReturnView`；When `/work memory approve|suppress|delete|--search`、打开 ReturnView；Then 记忆只接 `memory.candidate.promote`（approve）/`memory.candidate.discard`（suppress），delete 与 search 未接入 S5；promote 二次确认、只写候选状态、不自动注入 prompt（批准的项目检查候选正文保存规范化逻辑工作目录与验收版本，具体 Work 按当前验收命令、逻辑工作目录和验收版本匹配，PM Home 保留旧规则）；`Quarantined` 不得作为可用记忆展示；ReturnView 的 wire 字段恰为 `work, objective, acceptance, last_decision, unseen_receipts, stale_facts, generated_at_ms`，四段固定为①回执 `unseen_receipts`（条目携带 `receipt_id`）、②未完成义务 `acceptance`、③环境差异（`work.evidence_staleness` + 各证据 `observed_version`，经 `detail.read kind=evidence`）、④未决事实 `stale_facts`；`objective`/`last_decision` 只作上下文，不构成第五段；“等你决定”属于 `inbox`/`attention`。
- **验证方式** `crates/kiana-interactive/tests/memory_candidates.rs::{promote_discard_only,confirm_required,delete_search_unconnected,no_auto_inject,quarantined_not_usable}`、`return_view_segments.rs::{exact_fields,four_segments,zero_counts,zero_model_calls,waiting_on_user_not_in_return_view}`；`cargo nextest run -p kiana-interactive -E 'test(/memory_candidates|return_view_segments/)'`。
- **通过判据** 记忆 5 个用例通过；promote/discard 只经 `work.command`，带 `idempotency_key`；候选提升后仍需检索准入，不直接进 system 段；ReturnView fixture 键集合精确等于 7 个，四段逐字段与 fixture 相等（字段级一致，含数组顺序）、四段各自非聚合；**零 count/零摘要/零模型 token**：fixture 与渲染中不出现 `unread_count/receipt_count/stale_count/budget_delta/since_you_left/model_tokens`；数量只由客户端对收到的列表 `len()`；fake provider `request_count == 0`。
- **负向** 服务端多加计数字段 → 契约测试失败；`waiting_on_user` 被塞进 ReturnView → 失败；候选自动注入或自动 promote → 失败；未接入的 delete/search 发请求 → 失败。
- **兼容** `workbench.enabled=false` 时 ReturnView 不出现、模型调用数不变；不新增分区（复用 `return_view.get`、`acceptance.get`、`memory_candidates.list`）。

### 旧 AC 到 v2 AC 的映射（保留项不丢失）

| 旧 AC | v2 AC | 说明 |
|---|---|---|
| AC01 命令元数据 | AC19 | 保留并加注册表化 |
| AC02 `/help` | AC20 | 保留；新增工作台键位页 |
| AC03 headless 分发 | AC21 | 保留；新增 `/work` 读写分流 |
| AC04–AC07 `/status` `/cost` `/usage` `/context` | AC22 | 合并为一个 AC，逐命令快照 |
| AC08 `/doctor` | AC23 | 保留；新增 fixture 检查项 |
| AC09 `/autocompact` | AC24 | 保留 |
| AC10–AC11 `/init` `/review` | AC25 | 合并 |
| AC12 四只读面板 | AC26 | 保留 |
| AC13–AC14 队列 | AC27 | 合并 |
| AC15–AC16 粘贴 | AC28 | 合并 |
| AC17 图片 | AC29 | 保留 |
| AC18 diff | AC30 | 保留 |
| AC19 `/theme` | AC31 | 保留 |
| AC20 statusLine / title | AC32 | 保留；可选 Work 真值条目，默认关闭且字节不变 |

## DoD（完成定义）

1. **AC01–AC36 全部通过**。其中 AC01–AC18 是 Work 前台与横切质量门，AC19–AC32 是保留的工程层，AC33–AC36 是对象/阶段覆盖与未接入登记；任一 AC 的“通过判据”未满足即不算完成，不接受“主路径可用”代替。
2. **crate 级测试零失败**：`cargo nextest run -p kiana-session-core -p kiana-session -p kiana-interactive -p kiana-tui -p kiana-core -p kiana-config -p kiana-rpc-print`；新增快照已 `cargo insta review` 并提交 `*.snap`，无遗留 `*.snap.new`。
3. **静态检查**：`cargo clippy -p <改动 crate>` 无新增 warning；`cargo fmt --check -p <改动 crate>` 通过。**禁止用 `cargo fmt` 修改文件**，只能 `--check` 后手改。
4. **序列化纪律**：新增/修改的落盘、协议、模型 JSON 全部走 `kiana-json`；`grep -R "serde_json::to_string" crates/kiana-interactive/src crates/kiana-tui/src crates/kiana-session-core/src` 在新增文件中为空；golden fixture 由 `kiana-json::stringify` 生成。
5. **关闭即旧行为**：`workbench.enabled=false`（默认）时，既有界面的快照与字节输出不变，`/work` 回退到现有 `execute_headless` 只读路径，不出现新交互；`enabled=true & readonly=true` 只新增只读工作台与只读徽标，不改既有界面字节。
6. **不新增依赖**：若确需新增，必须先更新 `ARCHITECTURE.md` 附录 A 并在 PR 说明；根 workspace 不得出现 `tauri`。
7. **文档同步**：
   - `docs/wiki/user/interactive-mode.md`：删除 `:141`、`:372` 附近“没有 /help”的过时描述，补两页帮助与工作台键位表。
   - `docs/wiki/user/settings.md`：补 `workbench.*`、`ui.paste.*`、`notifications.*` 命名空间与默认值；若 WP01 的名称不同，以 WP01 为准并在此引用。
   - headless 文档：补四类分发矩阵与 `/work` 读写分流、退出码。
   - CLI 文档：补 `/doctor --json`、`/work status --json` 的键序承诺。
8. **无障碍手工验收一次**：NVDA 或 Orca 各一条记录（线性顺序、审批可达、状态非颜色唯一），附在 PR 描述；`KIANA_A11Y=1` 快照入库。
9. **性能数据入库**：AC16 的 attach / ReturnView / 帧耗时 / 内存数据写入 PR 描述，参考机型号与命令可复现；指标采集脚本与 WP22 共用同一份，不各写一套。
10. **审计与安全**：AC17 的清洗属性测试与终端恢复测试通过；通知豁免有审计行；`git diff` 中无密钥、无绝对家目录、无临时调试输出。
11. **变更说明可追溯**：PR 描述逐条对应本文件「v2 变更说明」的删除 / 替换 / 新增，并链接 WP21 的协议文件路径。

## 任务切片

顺序原则：先协议与只读快照（S1），再信息架构与收件箱（S2），然后审批（S3）、回执与验收（S4）、预算与协作（S5）、横切质量（S6）。工程层 W1–W11 可与 S1–S2 并行，但 W1（元数据/帮助/headless 矩阵）必须先于 S1 的 `/work` 子命令注册，避免两套命令表。估时为单人当量，按 6 小时/人日。

### S1 协议线格式接入与只读快照（3–4 人日）

- **目标**：与 WP21 共建唯一线格式；TUI 侧建立 `ForegroundSource` 抽象与 `LocalForegroundSource`；`/work` 首次由快照驱动，只读、可回放。
- **抄写来源**：`ui-contract.md` 的 `ForegroundSnapshot` / `ForegroundDelta` / 5 种事件 / envelope / limits；`code-tui-host.md` 的 LocalSet、broadcast/mpsc、`CancellationToken` 用法。
- **改动落点**：`crates/kiana-session-core/src/work_protocol.rs`（若 WP21 已建则只加回放辅助，不复制类型）、`crates/kiana-interactive/src/workbench/{mod.rs,source.rs,local_source.rs,store.rs}`、`crates/kiana-interactive/tests/workbench_replay.rs`、fixtures 目录。
- **对应 AC**：AC01、AC02（只读部分）、AC04（回放部分）、AC18、AC33（矩阵骨架与 M30-P01/P18、M31-P01/P18 行）。
- **前置**：WP21 的 schema_version / 事件枚举 / limits 已冻结；未冻结时先用 `LocalForegroundSource` + 录制 fixture 开发，禁止另立类型。
- **风险**：协议与 TUI 同时改导致 golden 抖动 → 所有 fixture 由 `kiana-json::stringify` 生成，PR 中逐字节 diff；`LocalSet` 下跨任务发送 → 只用 `spawn_local` 与 `!Send` 存储，编译期不引入 `Send` 约束。

### S2 工作台信息架构、收件箱与 ReturnView（4–5 人日）

- **目标**：工作台四区（通知 / 收件箱 / 主内容 / 输入）+ ReturnView 排序 + InboxItem 读/确认分离；`/work` 子命令读族（board/list/status/decisions/inbox/return/receipts/evidence/facts/budget/compile/subpm/handoff/memory/portfolio）与 `?` 帮助。
- **抄写来源**：模块 30 §7.1 子命令表、§7.2 键位；`audit-tui.md` §2 第 13/23 行（队列冒充收件箱、无收件箱）；`ui-contract.md` 的排序键与 dedup 键。
- **改动落点**：`workbench/{layout.rs,inbox.rs,return_view.rs,commands.rs}`、`crates/kiana-tui/src/components/` 新组件、`crates/kiana-config/src/keybindings/mod.rs` 注册 `app.work.*`、帮助页。
- **对应 AC**：AC03、AC05（ReturnView 排序与零模型调用）、AC06（读/确认部分）、AC07（读子命令）、AC13、AC15（断点基线）、AC33（M30-P02/P03、M31-P07/P08 行）、AC34（决策读）、AC36（ReturnView 四段）。
- **前置**：S1 快照可用；W1 命令注册表可扩展。
- **风险**：排序键实现顺序错误 → 用固定 fixture 做精确序断言，不做集合比较；收件箱去重键含 `work_uid`，跨 Work 不得合并；窄屏四个断点必须同时出快照。

### S3 审批卡与审批中心（3–4 人日）

- **目标**：审批卡九态、`decision_seq` CAS、first-decision-wins（先到先得，不因 deny/allow 取值改变赢家）、自动复核撤回走独立 `Invalidated` 事件、单次 token、TTL、问题卡、批量仅 Reject；审批中心跨 Work 汇总；键位仅在卡片聚焦时生效。
- **抄写来源**：模块 30 §11.2 的 S3；`ui-contract.md` 审批九态与错误形状 `E_CONFLICT{current}`；`audit-tui.md` §2 第 6 行（三按钮审批）。
- **改动落点**：`workbench/approval.rs`、`workbench/components/approval_card.rs`、`crates/kiana-session` 的审批命令适配、假时钟测试工具。
- **对应 AC**：AC08、AC13（卡片聚焦键）、AC17（弹窗期间通知排队）、AC33（M30-P04/P05、M31-P10 行）、AC35（Grants 未接入登记）。
- **前置**：S2 主内容区可挂载模态层；审批后端状态机可用（若属 WP19/WP21，按其接口）。
- **风险**：CAS 与 UI 乐观更新冲突 → UI 只渲染服务端回执，冲突时整卡替换为 `current`；TTL 测试用假时钟，不用 sleep。

### S4 回执、证据、事实与验收门（4–5 人日）

- **目标**：四层完成语义在 UI 中永不合并；回执三态说明、证据内容寻址与分层上限、事实版本与 `needs_review`；验收三态裁决与五种 GateOutcome；删除 `/work accept|reject` 裸旁路，返工走变更请求。
- **抄写来源**：模块 30 §7.1 的 acceptance 子命令（accept 不提供、reject 删除、rework 新增）；`ui-contract.md` 的 ReceiptStatusView / Verdict / GateOutcome / FactVersion；`audit-tui.md` §2 第 3 行与 §5.4 的 G7/R73/M18。
- **改动落点**：`workbench/{receipt.rs,evidence.rs,fact.rs,acceptance.rs}`、`crates/kiana-session/src/panel_commands.rs`（移除 `finish_work_verification` 的 TUI 调用）、`crates/kiana-session/src/agent_session/work_api.rs`（仅保留内部/迁移用途并标注）、`tests/g7_regression.rs`。
- **对应 AC**：AC02（全量矩阵）、AC07（写侧删除）、AC09、AC10、AC33（M30-P06/P07/P08/P16、M31-P03/P04/P05/P06 行）、AC34（plan 读写与 contract 未接入登记）。
- **前置**：S1 快照含 receipt/verdict 字段；WP21 的 `return_view.get` 第二段（未完成义务）+ `work.header` + `plan.frontier` + `receipts.list` 可用；**不依赖已废弃的 `work.get`**；若后端尚无 AcceptanceGate，本切片只接只读展示，写路径等 WP21/WP23，不临时造门。
- **风险**：`finish_work_verification` 仍被其他路径调用 → G7 回归测试用 `grep` + 运行时 spy 双保险；Unverified 被误显示为完成 → 快照测试固定文案与图标，禁止“绿色即完成”。

### S5 预算、Compile、Sub-PM、handoff、记忆与 portfolio（4–5 人日）

- **目标**：BudgetLedger 整数 microdollars、最紧祖先、15% 预留、0–6 降级、`BudgetBlocked` 四动作；CompileReport 元数据；Sub-PM 深度 1；HandoffPacket 固定 schema；记忆候选审批；portfolio 只读视图；`/agents` 派工准入。
- **抄写来源**：模块 30 §11.2 的 S5；`ui-contract.md` 的预算 / Compile / handoff / SituationPacket 定义；`audit-tui.md` §2 第 12/18/19/20/24 行。
- **改动落点**：`workbench/{budget.rs,compile.rs,subpm.rs,handoff.rs,memory.rs,portfolio.rs,dispatch.rs}`、statusLine 的 Work 段适配。
- **对应 AC**：AC11、AC12、AC16（大列表与分页）、AC32（`work` 段）、AC33（M30-P09–P13、M31-P09/P11–P14 行）、AC35（Workspace/Recovery 未接入登记）、AC36（记忆候选）。
- **前置**：S4 验收状态可用；预算与 Compile 的后端字段由 WP21/WP23 提供；未提供时显示 `Unknown`，不估算。
- **风险**：浮点混入金额 → 所有金额 `i64` microdollars，序列化用 `kiana-json::format_js_number`；Sub-PM 递归 → 深度写死 1 并在 UI 显示“不可再派”；portfolio 聚合误用会话成本 → 只读 Work 账本。

### S6 焦点租约、无障碍、窄屏、通知与性能（4–5 人日）

- **目标**：Focus lease 单写者（10 分钟 TTL / 60 秒心跳 / epoch）、view_pin 仅本地、深链只预选、冲突返回 `E_CONFLICT{current}`；`KIANA_A11Y` 线性顺序；5 个断点；通知 outbox 与节流；渲染安全与终端恢复；性能预算达标。
- **抄写来源**：模块 30 §11.2 的 S6 与 §12.2 自动化；`ui-contract.md` 的 lease / DeliveryLevel / 节流数字；`audit-tui.md` §2 第 7/16/21 行。
- **改动落点**：`workbench/{focus.rs,notify.rs,a11y.rs}`、`crates/kiana-interactive/tests/{focus_lease,layout_matrix,notification_outbox,a11y_linear,workbench_perf}.rs`、`crates/kiana-tui` 的清洗与恢复钩子。
- **对应 AC**：AC05（lease）、AC14、AC15、AC16、AC17、AC33（M30-P14/P15/P17/P18、M31-P15/P16/P17/P19 行）、AC35（Profile/Scheduler/Integration/Egress/Audit/Model/Connector/WorkScope 未接入登记）。
- **前置**：S2–S5 的视图稳定；WP21 的 `owner_epoch` 与心跳字段可用。
- **风险**：心跳与 `LocalSet` 阻塞 → 心跳走独立 timer，不放在渲染循环；节流状态跨 Work 泄漏 → 键含 client_id；断线重连导致重复通知 → outbox 以 `(work_uid,kind,dedup_key)` 去重。

### 工程层切片 W1–W11（保留旧计划中与 Work 无关但合格的工作项）

| 切片 | 内容 | 主要落点 | 对应 AC | 估时 | 依赖 / 降级 |
|---|---|---|---|---|---|
| W1 | 命令元数据单一真源、`/help` 两页、headless 四类分发矩阵 | `crates/kiana-core/src/slash_commands.rs`、`crates/kiana-session/src/panel_commands.rs`、帮助组件 | AC19–AC21 | 3d | 无硬依赖；必须先于 S1 的 `/work` 注册 |
| W2 | `/status` `/cost` `/usage` `/context` 只读快照与 `--json` 键序 | `readonly_commands` 模块、TUI 面板、print 入口 | AC22 | 2d | WP13 的 result 信封未落地时只固定本 WP 键，后续只加不删 |
| W3 | `/doctor --json`、`/autocompact` | `doctor.rs`、`PrintRuntimeHost::doctor_report` | AC23–AC24 | 1.5d | 设置写入沿用 `with_lock_atomic`；WP01 未落地时只读合并层 |
| W4 | `/init` 预览、`/review` 只读 gh 调用 | `commands/init.rs`、`commands/review.rs` | AC25 | 1.5d | WP09 未落地时 `/init` 只做单阶段；`/help` 不列不存在命令 |
| W5 | `/agents` `/skills` `/hooks` `/mcp` 只读面板与空态 | `components/{agents,skills,hooks}_dialog.rs`、`commands/panels.rs` | AC26 | 2d | WP06/12/17 未落地时只读原始配置；`/mcp` 始终扩展优先 |
| W6 | 队列批量出队（文本、附件、compaction 顺序） | `render.rs` 的 `restore_queued_messages_to_editor` 调用链 | AC27 | 1d | 无 |
| W7 | 粘贴持久化配置化（sha256 / 0600 / 原子 rename / 去重） | `kiana-tui` editor 粘贴路径、`ui.paste.*` | AC28 | 1.5d | 键名以 WP01 schema 为准；未落地时先集中到 `settings_snapshot()` |
| W8 | 图片附件进 `PromptOptions.images` | 编辑器粘贴与路径插入 | AC29 | 1d | 无 |
| W9 | diff 默认字节兼容与无真彩降级 | diff 渲染组件 | AC30 | 1.5d | WP20 集成前保持 `diff.syntaxHighlight=false` 默认 |
| W10 | `/theme` 预览 / 应用 / Esc 回滚 | 主题选择器、设置写入 | AC31 | 1d | 写盘原子性归 WP01；本 WP 不改共享写语义 |
| W11 | statusLine 双模式、terminalTitle 清洗、键位冲突修复 | statusLine 适配器、`terminal_title.rs`、`kiana-config` | AC32（并支撑 AC13） | 2d | WP07 信任门未落地时用 `ProjectTrustStore::get(cwd) == Some(true)` |

说明：W1–W11 可与 S1–S2 并行，但 W1 是 S1 的前置；W5 与 W11 涉及的外部 WP 若延期，按表中降级实现，不阻塞 S3–S6。工程层与 Work 层的验收互不替代：Work 层通过不能豁免 W 层既有行为回归。

## 依赖与开放问题

### 主依赖链（必须写进排期）

**WP21（协议）→ WP15 / WP22 → WP23 → WP24。**

- **WP21 先行**：唯一线格式（envelope、5 种 ForegroundEvent、`ForegroundSnapshot` / `ForegroundDelta`、limits、错误形状、`return_view.get` 的第二段 obligations）由 WP21 冻结；WP15 与 WP22 只消费，不各写一份。`work.get` 仅为旧投影，不新增字段、不作为本计划的数据源。
- **WP15 与 WP22 并行**：WP15 做 TUI，WP22 做 Desktop；两者共用 WP21 的类型与同一份 golden fixture、同一份 message id catalog、同一份性能采集脚本（AC18）。WP15 不实现 Desktop，不引入 Tauri。
- **WP23 在两者之后**：WP23 的端到端与跨进程场景需要至少一个前台可用；若 WP23 提前，只能使用 `LocalForegroundSource` + 录制 fixture，不得声称多端能力。
- **WP24 最后**：依赖 WP23 的集成结果。
- **WP21 未合并时**：WP15 的 S1 只做 `ForegroundSource` trait、`LocalForegroundSource` 与回放；`work_protocol.rs` 缺失即视为硬阻断，不允许在 `kiana-interactive` 里复制一套类型（AC18）。

### 设计模块阻断（只列硬阻断，完整矩阵见模块 30 §11.2）

| 被阻断的切片 | 阻断条件 | 未满足时的处理 |
|---|---|---|
| S1 | WP21 的 schema_version / 事件枚举 / limits 未冻结 | 只做本地 source 与回放，不合并 UI；不复制类型 |
| S3 | 审批状态机与 `decision_seq` 后端不可用 | 只渲染只读审批列表，不提供 approve / deny 按钮 |
| S4 | AcceptanceGate 不可用或仍允许裸 `finish_work_verification` | 只读展示 verdict；写路径整体延期，不做“临时门” |
| S5 | 预算账本 / CompileReport 字段不可用 | 显示 `Unknown` 并标注字段缺失，不估算金额与进度 |
| S6 | `owner_epoch` / 心跳字段不可用 | 只做本地 view_pin，不启用跨端 lease，不发送心跳 |

### 其它 WP 依赖与降级

| WP | 依赖点 | 未落地时的降级 |
|---|---|---|
| WP01 配置真源 | `ui.paste` / `diff` / `statusLine` / `terminalTitle` / `workbench` 从合并层读取 | 先走 `SettingsManager` 类型化 getter，集中在一个 `settings_snapshot()` 函数，WP01 落地后只改该函数 |
| WP03 配置诊断/热加载 | 未知键告警、`/status` 配置来源、statusLine 热更新 | `/status` 至少列 global/project 两个路径；新键暂不做未知键告警 |
| WP06 hooks | `/hooks` 面板展示合并后的 hooks 与事件名 | 直接读 settings 原始 hooks（只读） |
| WP07 信任门 | 命令型 statusLine 的信任判定与文案 | 用 `ProjectTrustStore::get(cwd) == Some(true)` |
| WP09 plan/ask | `/init` 多阶段版、`/help` 中的 `/plan` | `/init` 只上单阶段；`/help` 不列不存在的命令 |
| WP12 Work/多代理 | `/agents` frontmatter 全字段与来源 | 只列 name/source/description；派工准入等 S5 |
| WP13 headless 契约 | 命令级 `--json` 信封与键序统一 | 先固定本计划所列键，WP13 落地时只加不删 |
| WP14 会话检查点 | `/status` 会话文件路径、`/context` 压缩边界 | 直接读 `SessionStats.session_file` 与 `context_usage` |
| WP17 MCP | `/mcp` server 状态 / tool 计数 API；写操作 | fallback 只读配置；扩展注册时完全走扩展 |
| WP19 运维 | `/usage` `/cost` 与账单 / OTel 口径一致 | 先用 `usage_totals`，不新增统计源 |

不依赖：WP02（CLI/profiles）、WP04（权限规则）、WP05（shell）、WP08（沙箱）、WP16（工具/web）、WP18（模型认证）。WP20 若需要 `/help` 全量快照，以本计划的为准。

### 开放问题（每条给建议，按建议执行）

1. **工作台灰度开关（已定并登记）**：新增 `workbench.enabled`，默认 `false`；`workbench.readonly` 默认 `false`，仅在 `enabled=true` 时生效。S1/S2 合入时 `enabled` 保持关闭；`enabled=true & readonly=true` 为只读投影，`enabled=true & readonly=false` 才开放写。两键登记进 WP01 schema，缺键按 `false` 读取、不做迁移写回（详见“默认值必须保持现状”表）。理由：关闭即旧行为是 AC 的兼容底线，用总开关而不是改默认值来灰度，回滚成本最低；稳定一个版本后再讨论移除。
2. **TUI 数据源：进程内还是连 daemon**：建议 v1 用 `LocalForegroundSource`（进程内、`LocalSet`、broadcast/mpsc），只在 WP21 host 可用时增加 daemon source。理由：避免在协议未稳时引入 IPC 故障面；进程内路径可用 `CancellationToken` 直接取消；两条 source 共享同一 trait，后续切换不改 UI。
3. **F2 / F10 / Alt 被终端吞掉**：建议斜杠路径为第一等价物，功能键 best effort；`?` 与 `/work` 必须完成同样动作。理由：SSH、tmux、macOS 终端默认截获这些键；把可用性押在功能键上会让远程用户体验不可预测。
4. **headless 是否允许 `/work` 写命令**：建议 Unsupported，exit 2，并提示到 TUI/Desktop 操作（AC21）。理由：写操作需要审批上下文、焦点租约与幂等键，headless 缺少这些保障；开放写路径会绕过 G7。
5. **审批 `decision_seq` 依赖模块 19**：建议若 19 未就绪，审批只读展示，不提供本地 CAS 或“临时状态”。理由：本地 CAS 会与真正后端产生双写者，破坏 first-decision-wins 与审计；宁可晚一个切片。
6. **主题预览键与 `ctrl+t`**：建议不新增全局 chord，预览在 `/theme` 选择器内用方向键，`Esc` 回滚；`ctrl+t` 继续是 `app.thinking.toggle`。理由：全局键位已紧张，冲突检测只能发现已注册键，无法发现终端级冲突；选择器内交互最稳。
7. **`/help` 是否展开 `/work` 子命令**：建议 TUI Commands 页把 `/work` 作为一个条目并可在详情页展开子命令，headless 只列 `/work` 一行。理由：保持 AC20 的 42 行阈值稳定；子命令增长不导致帮助快照频繁变动。
8. **`/status` 是否展示多个 Work**：建议不展示，新增 `/work status` 与 statusLine 的可选 Work 条目（见 AC32）。理由：四个只读命令的键序已被消费者依赖（AC22）；把 Work 塞进 `/status` 会破坏现有 `--json` 契约。
9. **通知通道**：建议只用 TUI 内通知 + outbox + 可选 OSC 9，不在 WP15 引入系统通知依赖。理由：系统通知涉及平台权限与额外依赖（需同步附录 A）；outbox 已保证断线不丢，OSC 9 覆盖常见终端。
10. **国际化范围**：建议默认 `en`，提供 `zh` catalog，所有 UI 文案走 message id，协议文本不带 locale。理由：AC14 需要可测试的缺失键行为；协议若带 locale 会污染跨端对等与快照。
11. **深链行为**：建议深链只预选条目（`view_pin`，仅本地），不改变 focus、不自动 approve。理由：深链来自外部，不能绕过单写者租约；预选让用户看到目标后再决定是否获取焦点。
12. **清洗白名单**：建议只放行白名单 SGR、经 scheme 校验的 OSC 8，以及既有 OSC 133 / 7501；其余 CSI / OSC / DCS 在渲染与通知边界一律剥离。理由：AC17 的属性测试需要明确白名单；证据原文仍按内容寻址保存，展示层永不信任。
13. **`/init` 目标文件**：建议 `AGENTS.md`；已存在时显示差异并等待确认，不覆盖。理由：`CONTEXT_FILE_CANDIDATES` 首选 `AGENTS.override.md`、次选 `AGENTS.md`（`crates/kiana-resources/src/loader/context_files.rs:43-49`），仓库同时有 `CLAUDE.md` 与 `AGENTS.md` 的历史包袱；默认 `AGENTS.md` 与加载顺序一致。
14. **`/autocompact` 持久化范围**：建议沿用全局 settings 并在文档写明。理由：压缩是成本策略，跨会话生效更符合预期；与 `/thinking` 的会话级语义不同，需在帮助文本中说明。
15. **`/context` 是否分段**：建议本计划只显示总量与已有计数，分段等 usage 管线提供估算器后再做。理由：没有估算器时拍脑袋分段会产生假精度；AC22 只承诺现有六键。
16. **statusLine 双模式**：建议 `items`（跨平台稳定）与 `command`（灵活、需信任门）都做，默认 `none`。理由：`command` 能满足脚本用户，`items` 是无信任门时的安全默认；两者共享同一渲染槽位。
17. **队列出队是否可撤销**：建议不自动回队，保留编辑器撤销历史即可。理由：自动回队会与“已提交”语义冲突，且出队后用户可能已编辑；文档写明 `app.message.dequeue` 的行为。
18. **`diff.syntaxHighlight` 默认值**：建议保持 `false`，WP15 不改默认。理由：AC30 要求默认输出逐字节与基线一致；改默认需版本化迁移，归后续 WP。
19. **配置写盘原子性**：建议 `/theme` 与 `/autocompact` 的写路径统一走 `with_lock_atomic`（临时文件 + rename）；若该 API 不可用，则拒绝写入并提示，而不是退回非原子 `write_utf8`。理由：`SettingsStorage::with_lock` → `write_utf8` 在 `crates/kiana-config/src/settings/storage.rs:319-329` 的注释已说明可能留下空文件或半截内容；跨切面语义归 WP01，WP15 只选择安全路径，不改共享实现。

