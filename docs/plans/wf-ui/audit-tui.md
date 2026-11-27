# 旧 TUI / 命令计划审计

- 审计日期：2026-11-27
- 审计对象：`/tmp/kplan/plan/WP15-commands-tui.md`、`/tmp/kplan/feature-gap/04-tui-input.md`、`/tmp/kplan/feature-gap/05-tui-render.md`
- 对照基线：`/tmp/kplan/work-design/00-OVERVIEW.md` 及 `modules/02`、`03`、`04`、`05`、`06`、`07`、`11`、`12`、`13`、`15`、`16`、`17`、`19`、`20`、`24`、`27`、`28`
- 证据规则：本审计只引用实际读过的文件。`reference_project` 下的引用均标到 `path:line`；没有在参考项目中找到对应实现的，明确写“无参考”，不编造标题、编号或数字。

## 结论先行

旧计划是**编码 agent 的外壳补完计划**，不是 Work 模式的前端计划。

它把命令、输入、渲染、队列、粘贴、主题、状态行这些“会话容器”做得相当细，工程验收也写得具体；但它的主语始终是“一个会话里的一个 agent”。它没有 Work 账本、没有 PM 决策、没有回执、没有事实版本、没有验收三态、没有收件箱 / ReturnView、没有预算、没有记忆候选审批、没有 Sub-PM 树、没有 CompileReport，也没有多客户端一致性。

`00-OVERVIEW.md:443` 已经给出正确方向：“`/work` 只读面板 + 收件箱；展示 Unknown/Unverified，不宣称完成”。但旧 WP15 只做了前半句，且只是一个只读列表；收件箱、ReturnView、Unknown/Unverified 的视觉与交互完全缺失。`00-OVERVIEW.md:437` 也明确 WP09 的 todo 要并入 06 计划图与 04 注意力收件箱，不再维护独立“待办状态”，而 05 仍在计划新增 TodoWrite + Todo 面板。

用户评价“做得很一般”在 Work 交互层面是准确的。但不应把所有内容推倒：命令契约、headless 分发、稳定 JSON、粘贴存储、diff 默认兼容、主题预览、statusLine 信任门等工程细节值得保留，只是要换掉它们所服务的模型。

判定标准采用新设计的四权分离：

1. 对话不等于 Work；
2. 决策不等于执行；
3. 事实不等于对话或检索结果；
4. 提交不等于验收。

旧计划在四条上都没有明确立场，默认“会话里显示的”就是“用户需要知道的”，“agent 说完成”就是“完成”。

---

## 1. 旧计划结构与每个 WP / AC 的一句话概述

### 1.1 WP15：唯一的 WP

`WP15-commands-tui.md` 的结构是：

1. 目标与范围（含明确不做）；
2. 默认值必须保持现状的兼容性硬约束；
3. 分发模型（Builtin command / extension / headless）；
4. 现状证据（命令表面、队列与粘贴、渲染与主题）；
5. 可抄来源表；
6. 20 条验收条件（AC01–AC20）；
7. 13 个实现步骤（S1–S13）；
8. 依赖的其它 WP；
9. 开放问题（13 条）。

范围上，它明确把 `/work`、`/agents` 的创建 / 编辑 / 运行排除，只做只读列表，交给 WP12 / WP24（`WP15-commands-tui.md:68`）；`/plan`、`/todo`、AskUserQuestion 交给 WP09（同文件 `:64`）；桌面 GUI、通知中心交给 WP22 / WP23 / WP19（同文件 `:72`）。也就是说，WP15 自己承认 Work 前端不在本计划内。

#### WP15-AC01–AC20 一句话概述

- **WP15-AC01 命令元数据单一真源**：把内建命令从 25 个扩到 38 个，名称、描述、参数提示只维护一份，并固定序列化字段顺序，作为 RPC / 扩展可见契约。
- **WP15-AC02 `/help` 两页与 headless 文本**：`/help` 分两页展示命令，headless 下输出稳定文本；窄终端下仍可读。
- **WP15-AC03 headless 分发契约**：表驱动定义每条新命令在 Text / Unsupported / Prompt / Host 四种 headless 策略下的 stdout、stderr、退出码与是否调用模型。
- **WP15-AC04 `/status` 只读快照**：输出固定键序的只读 JSON（version / model / provider / sessionId / cwd / permissionMode / configFiles），不调用模型、不写状态。
- **WP15-AC05 `/cost`**：展示会话成本总量与分项，数字走 `kiana-json` 规则，未知值显示 `null`/unknown 而不是 NaN。
- **WP15-AC06 `/usage`**：展示四类 token 桶、缓存命中率与上下文占比。
- **WP15-AC07 `/context`**：展示 used / window / percent / remaining；数据未知时显示 unknown，不显示 0%。
- **WP15-AC08 `/doctor` 与 `--json`**：TUI 与 CLI 同源诊断，状态分 ok / warn / fail；缺失 hook 等能力时 headless 返回 Unsupported 与退出码 2。
- **WP15-AC09 `/autocompact`**：on/off 写 settings；非法参数不写；损坏的 settings 不被静默覆盖。
- **WP15-AC10 `/init`**：只生成 prompt，按 AGENTS.md 优先级处理已有文件，已有文件走“改进”而不是覆盖。
- **WP15-AC11 `/review`**：生成 GitHub review 的 prompt，不直接执行不可见副作用。
- **WP15-AC12 `/agents` `/skills` `/hooks` `/mcp` 只读面板**：四类资源只读展示，空态一行，MCP 保持扩展优先。
- **WP15-AC13 队列批量出队（文本 / 顺序 / 光标）**：一次把可编辑队列项合并回编辑器，保持顺序、光标偏移与文本；空队列与重复调用是 no-op。
- **WP15-AC14 队列附件与 compaction 归属**：出队时恢复图片与粘贴内容，并正确归属 compaction 产生的队列项。
- **WP15-AC15 粘贴折叠可配置**：大段粘贴折叠为 marker，阈值可配置。
- **WP15-AC16 粘贴内容持久化与清理**：粘贴存储用 sha256 命名、0600 权限、原子 rename，并按策略清理。
- **WP15-AC17 图片粘贴进入 `PromptOptions.images`**：图片不再只写临时路径，而是进入提交参数并以 `[Image #n]` 呈现。
- **WP15-AC18 diff 渲染**：增加语法高亮、词级高亮、上下文行控制；默认输出必须与旧版字节一致。
- **WP15-AC19 `/theme`**：主题预览、应用、取消；`Ctrl+T` 在预览中切换语法高亮；自定义主题缺 token 时继承默认色板。
- **WP15-AC20 statusLine 与 terminalTitle**：statusLine 支持内置条目与命令两种模式，命令型有信任门与超时；terminalTitle 支持模板。

#### S1–S13 一句话概述

- **S1 命令元数据、能力表、`/help`、print 拦截骨架（2 天）**：建立单一命令注册表与 headless 分发骨架。
- **S2 只读快照命令 `/status` `/cost` `/usage` `/context`（2 天）**：四个会话统计命令的统一只读输出。
- **S3 `/doctor` 与 `--json`（1.5 天）**：诊断检查项与 CLI 同源输出。
- **S4 `/autocompact`（0.5 天）**：设置开关与安全写盘。
- **S5 `/init` `/review`（1 天）**：两个 prompt 型命令。
- **S6 只读面板 `/agents` `/skills` `/hooks` `/mcp`（2 天）**：四类资源的只读浏览。
- **S7 队列批量出队（文本 / 顺序 / 光标）（1.5 天）**：队列合并回编辑器。
- **S8 粘贴折叠配置 + 持久化（2 天）**：粘贴阈值与存储。
- **S9 图片附件（编辑器 + 提交）（2 天）**：图片粘贴到 `PromptOptions.images`。
- **S10 队列附件还原（0.5 天）**：出队恢复图片与粘贴。
- **S11 diff 渲染（2 天）**：语法、词级、上下文。
- **S12 `/theme` 选择器（1.5 天）**：预览、应用、回滚。
- **S13 statusLine + terminalTitle（2 天）**：状态行与标题模板。

按文档给出的工日相加约 20.5 人日。20 条 AC 全部是“外壳能力”验收，没有一条以 Work 为单位，也没有一条要求展示 Unknown / Unverified / Submitted / Accepted / budget / evidence。

### 1.2 `04-tui-input.md`：输入与交互的缺口清单

这份文档不是 WP / AC 结构，而是一张 52 行的能力对照表（Claude Code / Codex / Kiana 现状 / 证据 / 优先级 / 工作量 / 建议做法），加上“用户现在怎么配置”“现有问题”“建议的配置形态”“Kiana 独有能力”。

文档自述：52 项中 39 项完整、6 项部分、1 项 stub、6 项缺失（`04-tui-input.md:7`）。结构上分为四块建议：

1. **键位**：保持扁平 id，补 `keybindings.json` 的 schema、version、layers、chords 与诊断（同文件 `:116`）。
2. **设置**：把 TUI 行为收进 `settings.json`，覆盖 `editor.history`、`editor.mode`、`input.chordTimeoutMs`、completion、accessibility、terminal、images（同文件 `:137`）。
3. **CLI 与命令**：增加 `--screen-reader`、`--editor-mode`、`--keybindings`、`--check-config`、`--image` 与 `/keybindings` `/vim` `/memory` `/remember` `/forget` `/terminal-setup`（同文件 `:164`）。
4. **校验、迁移与可发现性**：统一诊断 `{source,path,field,severity,message}`、版本化迁移、平台验证（同文件 `:179`）。

它抓到的关键缺口包括：

- 历史只在内存、上限 100，没有跨会话持久化与 Ctrl+R 搜索；Ctrl+R 被 `app.session.rename` 占用（`:7`、`:25`）。
- vim 模式是 stub；没有 send-now、行中斜杠命令、`#` 记忆快捷、拖拽（`:7`）。
- 交互式图片粘贴只写临时文件路径，不进入 `PromptOptions.images`（`:7`）。
- 键位非法时静默丢弃，冲突只计算不展示，项目 / 本机层对多数设置不生效（`:7`）。
- `Shift+Tab` 已绑定 thinking level，权限模式只能用 `/permissions` 的 `m` 键（`:52`）。
- `Ctrl+O` 只展开工具输出，没有独立 transcript overlay（`:53`）。
- 读屏 / 减动效只能靠环境变量（`:7`）。
- 历史 / 粘贴阈值硬编码。

这些缺口本身多为真实工程问题，其中键位冲突与可达性在后面的第 3 节会展开。但这份文档同样没有 Work 维度：它把“输入”限定为对单个会话的文本输入，没有“用户在多个 Work 之间选择焦点”“回答一个阻塞问题”“批准一个验收候选”的输入模型。

### 1.3 `05-tui-render.md`：渲染与反馈的缺口清单

这份文档是 46 行能力对照表，开头判断 Kiana 的 TUI 渲染链路“已经是一个完整可用的实现，而不是移植期的空壳”，并列出缺口（`05-tui-render.md:5`）：

- 代码块高亮只覆盖 21 种急加载语言。
- 审批拒绝无法填写原因（`:39`），审批时不能编辑命令 / 参数（`:40`）。
- 通知没有通道、焦点判定与事件选择，只有 `enabled` 布尔与 OSC 9（`:49-50`）。
- 没有 Todo 面板：全仓无 TodoWrite 工具，计划新增“新 todo 工具 + 持久化 + footer 上方 5 行面板 + Ctrl+T”（`:53`）。
- 子 agent 实时嵌套视图只有部分实现，计划补“可打开 transcript、观察与干预”（`:54`）。
- 状态行只能通过 FooterFactory 整体替换，终端标题硬编码（`:21`、`:44`）。
- 没有 output styles、diff 语法高亮 / 并排模式、色盲 / ANSI 主题，自定义主题 token 校验是静默的。

建议的配置形态覆盖 statusLine、terminalTitle、notifications、diff、todo、subagents、markdown.syntaxHighlight、outputStyle（同文件 `:126-208`）。文档还列出了 Kiana 的独有能力：Mermaid、LaTeX、流式围栏裁剪、系统主题生成、终端能力覆盖、OSC 7501、审批风险提示 / Ctrl+Enter / ModalArbiter、屏幕阅读器线性布局、用户可扩展 i18n、`/diff` 安全限制、OSC 133 等（同文件 `:208` 起）。

同样，这份文档把“子 agent 实时嵌套视图”当作渲染问题，把“Todo 面板”当作独立状态，把“通知”当作 toast / OSC，把“审批”当作一张卡片。它们正好是旧 Work 模型最集中的残留点。

### 1.4 三份文档的共同结构问题

1. **验收单位是功能，不是用户任务**：AC 全部可以单命令、单组件验收，没有“用户如何在 5 个 Work 之间判断哪个需要我”“如何确认一个结论适用哪个版本”“如何看出某事实已过期”。
2. **没有主对象**：三份文档的主语是命令、输入框、组件、通知；没有 Work、Run、Receipt、Evidence、Acceptance、Budget、Fact 这些一等对象。
3. **没有权限 / 真相语义**：没有“谁能写 Accepted”“UI 能不能显示完成”“Unverified 如何呈现”“agent 声明与系统验证的区别”。
4. **没有跨端状态模型**：默认单进程、单终端、单会话；`--json` 被当作多端能力的全部。
5. **证据表做得好**：大量 `file:line` 现状证据与“可抄来源”表，这是值得保留的工程习惯；但这些证据只证明“现有代码如何”，没有回答“Work 交互应该怎样”。

---

## 2. 基于旧 Work 模型的地方与替换清单

旧模型残留不只是一处写着 `WorkGraph` 的代码；更多是**默认假设**。下面按“旧计划中的位置 → 旧假设 → 新对象 / 决策”逐条列出。

| # | 旧计划位置 / 旧假设 | 为什么是旧模型 | 应替换为的新对象 / 决策 |
|---|---|---|---|
| 1 | `WP15-commands-tui.md:68`：`/work` 只做只读列表，创建 / 编辑 / 运行交给 WP12 / WP24 | 把 Work 当作一个可浏览的会话产物列表，而不是对话前台 | Work 前台：每个会话最多一个 `active_focus`；`ReturnView` 由账本与时间线派生，排序为 `(waiting_on_user DESC, open_obligations DESC, last_activity_ms DESC, work_id ASC)`，零模型调用（03，`03-conversation-focus.md:124,172-178`）；未读回执、过期事实、证据适用版本都进入 ReturnView |
| 2 | `/work` 列表、`/tasks` 列表、会话面板（`05-tui-render.md:52`；`WP15:68`） | 以 session / 父会话分组，节点只有会话内 `work_id`，没有 `work_uid`；空图取不到，`skipped_sessions` 只计数 | `WorkHeader` / `WorkLedger` 的 `work_uid` 身份（02）；`PortfolioSnapshot` 按 `work_uid` 聚合，带 `watermarks`、`computed_at_ms`、`incomplete: Vec<ReadGap>`；分组只用于展示，不是授权；租户分区；**明确不复用 `WorkGraph` / `WorkGraphSet`**（28 D11，`28-work-portfolio.md:294-306`） |
| 3 | 旧 Work 计划的 accept / reject 按钮（WP15 未做，但 WP12 / WP24 的旧语义仍在） | 提交即验收；UI 可以直接把结果标成完成或拒绝 | `AcceptanceGate` 是唯一写 `Accepted` / `Rejected` 的地方（16 D14）；`AcceptanceKey` 绑定 scope、criteria 版本与 hash、submission seq、artifact digest、test-source hash、environment、revision；裁决三态 `Passed / Failed / Unverified`；`Passed → Accepted`、`Failed → Rejected`、`Unverified → Submitted`；7 天 TTL、24h / 72h 提醒、`stale_unverified`；基础设施故障记 Unverified，不自动拒绝（16 D5） |
| 4 | `05-tui-render.md:54`：子 agent 实时嵌套视图，可打开 transcript、观察与干预 | 把多 agent 当成一个 run 树 + 嵌套 transcript；UI 的主视图是执行链 | 子 Work / Sub-PM 是一层 `depth=1` 的 child Work（07）；PM 只收 `SituationPacket`，不读 worker transcript（05 D1）；UI 展示 `DispatchContract`、回执结论、证据定位、适用 revision、预算与验收状态，而不是原始工具日志；PM 决策动作是封闭 10 动作集（05 D2，`05-pm-orchestrator.md:156-164`） |
| 5 | `05-tui-render.md:53`：TodoWrite + 持久化 + footer 上方 5 行 Todo 面板 + Ctrl+T | 维护一套独立“待办状态”，与计划、验收、事实脱节 | 06 的计划 DAG：`PlanRevision` / `PlanTaskState` / 前沿 / 关键路径 / 阻塞；任务不是 todo，必须拥有可执行验收；`00-OVERVIEW.md:437` 明确“不再各自维护一套待办状态”；计划审批绑定 revision + `steps_digest`（04 D13） |
| 6 | `05-tui-render.md:38-40`：审批卡允许一次 / 总是允许 / 拒绝；缺口只是“拒绝原因”和“编辑命令” | 把审批当成本地 UI 的模态选择；“总是允许”会绕过单次授权 | Approval Center（19）：PermissionEngine 只提出 ask，Approval Center 决定；队列状态机 `Pending → ApprovedPendingExecution → Executing → Executed / Failed / OutcomeUnknown` 或 `Pending → Denied / Expired / Invalidated`；单次 `ApprovalToken` 绑定 resource / action / TTL / count；`decisionSeq` CAS 首决定胜；执行 lease 前 deny-wins；完整可执行载荷披露、不用省略号替换；`SecretUse`；审批人 principal 绑定（19 D6/D7/D10；24 D7） |
| 7 | `05-tui-render.md:49-50`：通知只有 `enabled` 布尔 + OSC 9；缺通道 / 焦点判定 / 事件选择 | 通知是“回合结束”的提示，默认通知即打断；没有投递语义 | 27 通知投递：同事务 outbox、accepted / sent / seen、重试与抖动、去重 / 合并、升级阶梯、版本化深链、按接收者投影 / 脱敏、per-principal ack 水位（27 D1/D2/D9）；04 的注意力分级：四档 + 静默时段 + 安全穿透；权限需求不是打断标准（04 D8）；通知失败永不阻塞 Work（27 D1） |
| 8 | `05-tui-render.md:44`、`WP15-AC20`：statusLine 展示 model / provider / permission 等条目 | 状态行只描述会话 / 模型，不描述 Work 的真相 | 保留 model / provider 等会话条目，但 Work 级状态必须显示 active focus、Submitted / Accepted / Unverified、预算、未知项、待审批；TUI 最多只能宣称“Accepted”，不能把 agent 回执显示成完成（27 D3）；statusLine 的机器可读部分要版本化 |
| 9 | `WP15-AC05` / `AC06`：`/cost` 看会话成本，`/usage` 看 token 桶 | 成本是会话统计，不是 Work 的准入资源 | `BudgetLedger` 以整数 microdollars 记账（11）；预算按 Work / 维度（钱、token、时间、工具调用）拆分；派工前做预算准入与降级阶梯；区分估算 / 实际 / 未知；usage 不是账单权威 |
| 10 | `WP15-AC07`：`/context` 展示 token 百分比 | 上下文百分比被当成“PM 知道多少” | `CompileReport`（12 D12）：编译了哪些来源、哪些被省略、attestation、未知事实、编译版本；上下文百分比是会话级指标，不等于 SituationPacket 的决策信息 |
| 11 | `WP15-AC04`：`/status` 固定 version / model / provider / sessionId / cwd / permissionMode / configFiles | 状态是会话快照，且固定键会把 Work 状态永久挤出契约 | 扩展为 Work 状态：当前 focus、acceptance、budget、pending approvals、inbox 未读、repair、未知项；保留 `schemaVersion` 与只增不删的键序契约；状态从账本读，不做乐观 UI（`00-OVERVIEW.md:449`） |
| 12 | `WP15-AC12`：`/agents` 只读列表，展示 name / source / description | agent 是用户可选的 persona，不是有权限、预算、容量的执行主体 | 派工准入与 profile（07 / 09）：Worker / Sub-PM 的 permission ceiling、预算、容量、独立性级别；principal / tenant / visibility（24 D6–D8）；agent / service 是独立 principal，PM 只能收窄 capability（24 D8） |
| 13 | `WP15-AC13` / `AC14`：队列是输入缓冲区 | 队列被当成“待发送文本”；没有 Work 归属，也没有收件箱 | 保留会话输入队列，但把它与 Work 收件箱分开；队列项携带 `work_uid` / obligation；迟到的结果进入 `InboxItem` 而不是抢占前台（03）；批量出队、光标、附件恢复可以保留 |
| 14 | `05-tui-render.md:52`：`/tasks` 展示后台 shell / agent 任务 | 后台任务就是 Work；任务完成就是 Work 完成 | Work / child Work + Run 的生命周期（02 / 07 / 10）；`/tasks` 若要保留，只作为“当前会话的 Run / 工具进程”视图，不承担 Work 组合；Work 完成由 `CompletionPolicy` 与 `AcceptanceKey` 判定（02 / 16） |
| 15 | `WP15-AC03` / `AC04`：headless 只提供 `--json`，多端只有这一条路 | headless 输出等于多客户端；没有状态同步协议 | `ForegroundSnapshot` + `ForegroundDelta(seq)`；focus 单写者 lease；read-your-writes；`view_pin` 仅本地；离线只读；protocol v3 从账本读，不做乐观 UI（03；24；`00-OVERVIEW.md:449`） |
| 16 | 旧计划完全没有离线 / 重连设计 | 默认网络和 daemon 永远在线 | `RepairRequired` 修复卡（03）；lease 60s / 20s heartbeat / epoch / `StaleClaim`（04 D10）；接管 / 交还 / 停止（04 D11）；显式重启、默认取消（参考 codex 行为）；审批 token 过期 / `Invalidated`；通知重试与 ack（27） |
| 17 | 旧计划以本地 session 为身份 | 会话 id 就是用户 / 客户端身份 | principal / tenant / visibility（24）；每个真实入口注册 client，独立凭据绑定 principal，daemon 不继承登录态（24 D7）；history ≠ authority（24 D9）；客户端身份不能放进请求体冒充 body principal |
| 18 | `04-tui-input.md`：`#` 记忆快捷、`/memory` | 记忆是用户随手写的全局文本 | 记忆候选是唯一出口，不进 system、不进事实、不进证据（17 D2）；用户显式写入即时生效，后台抽取只提案（17 D4）；候选需要审批，不能由 UI 直接落库 |
| 19 | 三份文档都没有交接包 | agent 之间 / 人与人之间靠对话历史交接 | 04 D6：固定 schema（severity / state、summary、done、not_done、risks、next_actions、unknowns、evidence、assumptions、do_nothing、source_version）；接收者复述；一分钟视图 |
| 20 | `04-tui-input.md` 没有打断预算 | 任何通知都可以随时抢占用户 | 04 D9：跨 Work 打断预算，immediate=4 / active=1 / inbox=0，24/day 用户、8/day per Work、1 保留；固定冲突顺序；v1 不自动调阈值 |
| 21 | 没有多端认领 / 接管 | 多端只是各自打开同一会话 | 04 D10：lease 60s + 20s heartbeat + fencing epoch；回答冲突不覆盖；04 D11：接管 Work / Run / tool 三级粒度、权限收缩、stop / pause / cancel / deny / expire 五态区分 |
| 22 | `05-tui-render.md` 把工具输出、diff、transcript 当作真相展示 | 显示即事实；agent 的结论与验证结果混在一起 | `EvidenceRecord` 内容寻址、不可变（15 D3）；`Receipt` 的每条陈述三态：fact / assumption / unverified（15 D2）；`FactStatus` Current / Historical / Unknown（13）；回执绑定适用 revision；UNVERIFIED 永不晋升；UI 必须显示 unknowns、limitations、证据定位，而不是只显示结论 |
| 23 | `05-tui-render.md:49`：通知是回合结束 / 后台任务完成 | “回合结束”等于“事情完成”；没有收件箱投影 | `InboxItem` 按 `(work_uid, kind, subject_key)` 键控，带 priority、deadline_at、invalidates、fold、last_event_seq；义务排序；snooze；容量上限（04 D7）；通知只是投递尝试，收件箱是事件流投影 |
| 24 | 旧计划没有 Work portfolio | 一次只能看一个会话 / 一个 Work | 28 D11 `PortfolioSnapshot`：按 `work_uid` 聚合、watermark、incomplete / ReadGap、租户分区；28 D12 只输出 `ConflictConstraintSet`，不输出优先级 / blocked / 顺序；“阻塞”是 `(snapshot, candidate)` 的纯函数 |
| 25 | `WP15-AC20` / `05:44` 的 statusLine 只显示会话 | 状态行是装饰，不承载“是否完成 / 是否过期” | 保留装饰性条目，但任何 Work 进度指示必须来自账本与验收门；显示 `Submitted`、`Accepted`、`Unverified` 以及“最后一次验证的 revision”；绝不显示模型自述的 “done” |
| 26 | `WP15:68` 的“只读 /work 面板”本身 | 只读就是安全，只读列表就是 Work 前端 | 只读可以保留，但必须是 Work 前台的一部分：焦点、ReturnView、收件箱、证据下钻、修复卡；只读不等于完整，更不能因为“面板没有报错”就暗示完成 |

### 2.1 旧模型残留的三种形态

1. **显式残留**：`/work` 只读列表、`/tasks` 任务列表、Todo 面板、子 agent 嵌套 transcript、审批卡的 AllowOnce / AlwaysAllow / Reject、通知布尔开关。
2. **术语残留**：run、turn、session、task、agent、background task 被当作最终对象；没有区分 Work / Run / Attempt / Worker / Sub-PM。术语不统一会直接导致 UI 把“会话结束”显示成“Work 完成”。
3. **状态残留**：UI 状态来自本地会话与组件内存，而不是账本投影；没有 watermark、没有 revision、没有 acceptance、没有 budget。跨端一刷新就回到“看起来都对”的假象。

### 2.2 替换后的最小前端闭环

如果要满足 Work 模式，旧计划至少需要补成以下闭环，而不是在 WP15 上加几个面板：

1. **进入**：用户打开一个会话，看到 active focus + ReturnView（等待我的、未完成义务、上次结论、未读回执、过期事实）。
2. **判断**：每个 Work 卡片显示当前阶段、acceptance 状态、预算、未知项、最后验证 revision；点开是回执与证据，不是 transcript。
3. **决策**：需要用户时，按 04 的 ACT / ASK / DEFER 呈现；问题 1–3 个、选项 2–5 个、永远有自由文本；静默有四种状态与 per-ask `on_silence`。
4. **审批**：进入 Approval Center，看到完整载荷、资源 / 动作 / TTL / 次数、principal 绑定；单次 token；deny-wins；过期 / 失效 / outcome unknown 都有状态。
5. **验收**：只读展示 AcceptanceGate 的裁决；`Unverified` 仍然是 `Submitted`，不能显示成“通过”；7 天 TTL 与提醒可见。
6. **离开 / 回来**：迟到的结果进入收件箱，不抢焦点；ReturnView 零模型调用；多端用 snapshot + delta 收敛；断线时显示只读与待同步，不显示“失败”。
7. **审计**：任何“完成”都能下钻到证据定位、适用 revision、验证记录与限制；任何 Unknown 都显式存在。

旧计划没有这个闭环中的任何一环。它可以作为闭环里的“会话容器”层，但不能作为 Work 前端的实现计划。

---

## 3. 交互设计弱点

下面按任务要求逐类列出。严重度是审计判断：P0 表示如果不改，Work 模式会被显示成错误的确定状态；P1 表示会显著伤害可用性；P2 表示打磨项。

### 3.1 信息架构（P0）

**IA-1 命令优先，而不是 Work 优先。**
WP15 的 13 个新命令与 20 条 AC 都以“命令”为入口：`/status`、`/cost`、`/usage`、`/context`、`/doctor`、`/agents`、`/skills`、`/hooks`、`/mcp`。用户要先知道命令，才能知道系统状态。Work 模式的第一问题不是“我该敲哪个命令”，而是“现在有哪些 Work、哪个需要我、哪个结论还能信”。旧计划的 IA 没有回答这个问题。

**IA-2 没有主视图与返回视图。**
`/work` 只是一个只读列表（`WP15:68`）。没有 active focus，没有 `ReturnView`，没有“离开后回来看到什么”的固定结构。03 明确规定 ReturnView 的顺序：等待用户、未完成义务、最近活动、work_id，并且零模型调用（`03-conversation-focus.md:172-178`）。旧计划没有这个概念，因此用户离开再回来只能翻 transcript。

**IA-3 没有下钻层级。**
正确的层级应是 Work → 计划 / 任务 → 回执 → 证据定位 → 验证记录 → 事实版本。旧计划的层级是命令 → 输出 / 面板 → 详情；`/status` 是平铺 JSON，`/agents` 是平铺列表，diff 是单文件渲染。用户无法从“这个结论”跳到“它基于哪个 revision 的哪个证据”，也无法从“验收失败”跳到“失败原因属于哪条标准”。

**IA-4 会话、Work、Run、Agent 四层被压成一层。**
`/status` 只有 sessionId；`/tasks` 是后台任务；`/agents` 是 agent 列表；transcript 是对话。四者没有稳定的对象边界。结果是：状态行显示的是会话，通知说的是回合，列表说的是 agent，验收说的是 Work，但 UI 不告诉用户它们之间的关系。

**IA-5 没有 portfolio。**
用户有多个 Work 时，旧计划只能一个会话一个会话看。没有 28 D11 的 `PortfolioSnapshot`，没有 watermark / incomplete / ReadGap，也没有“分组不是授权”的提示。多 Work 场景下，用户无法判断“我看到的空列表是真的没有 Work，还是某个账本没读到”。

**IA-6 模态竞争。**
审批卡、主题选择器、问题、doctor、面板都通过 modal / selector 进入；但没有统一的 attention 优先级。一个低优先级通知可以和阻塞审批抢同一个屏幕。04 的 ACT / ASK / DEFER 与 04 D7 的义务排序没有进入 IA。

**IA-7 术语泄漏。**
旧计划大量使用 “task”“todo”“subagent”“background task”“turn” 作为用户可见词。新模型里这些词要么不存在（todo 并入计划），要么是子对象（Run / Worker），要么必须区分（Submitted vs Accepted）。UI 术语不统一会让用户把“子 agent 完成”理解为“Work 完成”。

**IA-8 只读面板被当成“安全”的终点。**
`/work` 只读、`/agents` 只读、`/hooks` 只读，似乎避免了写风险；但只读列表如果不展示 Unknown / Unverified / stale / incomplete，就会制造“看起来一切正常”的错觉。只读不是安全，**只读且不撒谎**才是安全。

### 3.2 空态 / 错误态 / 断线态（P0）

**ST-1 空态只有一行。**
AC12 要求“空态一行”，这对工程测试友好，但用户看到 “No agents found” 时不知道：是没有配置、没有权限、还是加载失败？参考 codex 的 `empty_state_policy.rs:4-16` 只在真正空的新会话显示装饰，其他视图保持无装饰；Kiana 需要的是**区分空、未知、不可读、失败**，并给出下一步动作。

**ST-2 没有 Work 级空态。**
需要至少四种：没有 Work；有 Work 但都不需要我；有 Work 但账本不可读（ReadGap）；有 Work 但焦点悬空（RepairRequired）。旧计划一个都没有。

**ST-3 没有 Unknown / Unverified / stale 的视觉语言。**
`WP15-AC07` 只规定 `/context` 未知时不能显示 0%，这是正确的单点；但 `status`、`usage`、`cost`、`agents`、`work` 都可能未知或过期。没有统一的 tri-state 标签、颜色以外的符号、以及“这个数字来自哪个 revision / 哪个 watermark”的说明。

**ST-4 没有 RepairRequired。**
03 规定焦点标记被裁剪、fork、导入、映射多义时，必须显示 `RepairRequired` 修复卡，提供选择 Work、重建焦点、查看账本错误、显式 `legacy on`；任何不确定都 fail-closed，不自动选“最近 Work”（`03-conversation-focus.md:240`）。旧计划没有修复卡，也没有“修复中”的临时状态。

**ST-5 断线态缺失。**
旧计划默认终端、daemon、网络都在线。没有“只读离线”“正在重连”“数据可能过期”“待同步写入”的状态；没有把传输失败与 agent 失败分开。OpenHands 的 `use-connection-error-grace-period.ts:12` 写得很清楚：“Lost transport is not evidence that the agent failed. Keep retrying.” 旧计划会把一次断线显示成任务失败或根本没有反馈。

**ST-6 审批状态不全。**
旧审批卡只有允许 / 拒绝 / 总是允许。新模型需要 Pending、ApprovedPendingExecution、Executing、Executed、Failed、OutcomeUnknown、Denied、Expired、Invalidated 等状态；还需要 decisionSeq、approver、TTL、secret 使用范围。旧卡无法表达“已批准但还没执行”“执行结果未知”“被后续决策作废”。

**ST-7 证据状态缺失。**
03 定义证据句柄 Available / Moved / Stale / Missing。旧计划的 diff / markdown / 工具卡没有证据句柄，也没有“这条证据对应哪个 revision、现在是否还适用”。用户看到的是一个旧截图式的结论，却不知道它已经过期。

**ST-8 错误分类粗糙。**
`/doctor` 只有 ok / warn / fail；headless 用退出码 2。这对 CLI 足够，对交互不够：需要区分配置错误、权限不足、daemon 不可用、账本不可读、验收基础设施失败、模型失败、预算耗尽、取消。不同错误对应不同的恢复动作，不能都显示为“失败”。

**ST-9 daemon 重启 / 崩溃没有交互语义。**
参考 codex 的 `daemon_recovery_tests.rs:11`：恢复需要显式重启，默认是取消。旧计划没有 restart / resume / cancel 的选择，也没有“已产生的副作用不重放”的提示。

**ST-10 损坏配置只做到“不静默覆盖”。**
AC09 的“损坏文件不被静默覆盖”是好的，但用户仍需要一个修复入口：展示损坏位置、备份、以只读模式启动、允许导出。仅返回一个错误不够。

### 3.3 窄终端 / 小窗口（P1）

**N-1 没有布局断点。**
旧计划只有 `/help` 的最小宽度与 diff 的单栏回退。审批卡、Work 卡片、回执、收件箱、主题选择器、doctor 面板都没有 40 / 60 / 80 列的布局定义。小窗口下要么溢出，要么把关键字段截掉。

**N-2 固定高度面板会挤掉输入。**
Todo 计划固定“footer 上方 5 行”。在 40x15 终端里，footer + 5 行 Todo + 输入框 + 提示行几乎占满；如果再有审批或问题，主内容没有空间。需要可折叠、可全屏、按优先级让位，而不是固定行数。

**N-3 标签页溢出没有策略。**
`/help`、主题选择器、设置选择器都可能有多个 tab / option。窄终端下没有“保持当前 tab 可见、左右溢出指示、预留新增按钮”的策略。参考 codex `sidebar_tab_strip.rs:1-4,68-98` 的做法是：空间不足时保持选中 tab 可见，左右显示 `‹` / `›`，右侧保留 add 按钮。

**N-4 审批载荷不能全屏。**
完整命令、完整 diff、SecretUse 的披露在窄终端里必然超出。旧计划只说“完整披露”，没有 full-screen / pager / 横向滚动 / 软换行策略。参考 codex `approval_overlay.rs:340,562-566` 提供 `open_fullscreen`，`:760-773` 展示完整命令而不是截断。

**N-5 diff 窄屏策略不足。**
StructuredDiff 只有在 gutter 会吃掉整个宽度时才退化为单栏（`StructuredDiff.tsx:54-60`）；旧 Kiana 计划只做单栏，反而没有并排，但也没有宽度缓存上限。终端 resize 会为每个宽度累积渲染副本；参考实现把缓存限制为 4 个变体（`:87-90`）。

**N-6 statusLine 截断会隐藏关键状态。**
`StatusLine.tsx:306-314` 用 `wrap="truncate"`；如果 Kiana 把 acceptance / budget / unknown 放进状态行，窄屏下最先被截掉的正是最重要的信息。需要字段优先级、可展开、以及“截断但可查看”的提示。

**N-7 CJK 宽度没有进入布局测试。**
中文、日文、emoji、组合字符的显示宽度会影响换行、光标、diff、表格。旧计划的测试矩阵没有覆盖。

**N-8 没有 40x15 / 80x24 / 120x40 的快照矩阵。**
参考 codex 至少有 78 列的 keymap picker 快照与 48 列的 responsive 快照（`snapshots/codex_tui__keymap_setup__tests__keymap_picker_narrow.snap:3,8`；`..._action_menu_responsive.snap:5`）。旧计划只要求“快照”，没有要求多尺寸。

### 3.4 键位冲突（P0）

**K-1 `Ctrl+T` 被三个功能同时占用。**
这是旧计划内部的直接矛盾：

- 现有 thinking 显示 / 隐藏使用 `Ctrl+T`（`05-tui-render.md:46`，键位 `keybindings/mod.rs:269-270`）。
- 05 计划新增 Todo 面板也用 `Ctrl+T`（`05-tui-render.md:53`）。
- WP15 的 `/theme` 预览又用 `Ctrl+T` 切语法高亮（`WP15-commands-tui.md:382`、`:506`）。

同一个键在同一 UI 里被三个功能解释，且都属于“全局 / 编辑器 / 预览”不同层。没有 layering 与优先级就无法实现。

**K-2 `Ctrl+R` 冲突。**
`04-tui-input.md:25` 明确指出：历史反向搜索缺失，因为 `Ctrl+R` 被 `app.session.rename` 占用（`keybindings/mod.rs:349`）。WP15 也确认这个冲突，并选择“不改默认键”（`WP15:129`）。这意味着历史搜索永远无法用最自然的键，除非做分层或改默认。

**K-3 `Shift+Tab` 冲突。**
`04-tui-input.md:52`：`Shift+Tab` 已绑定 thinking level，权限模式切换只能走 `/permissions` 的 `m` 键。计划建议新增 `app.permission.cycle` 默认 `Shift+Tab`，把 thinking 改 `Alt+T` 或可配置；但这会改变现有用户肌肉记忆，且没有冲突展示。

**K-4 Up 键与队列。**
WP15 开放问题 11 明确：Claude Code 用 Up 从空编辑器拉回队列，Kiana 的 Up 是历史浏览，且 `app.message.dequeue` 已绑定（`WP15:551` 附近）。计划建议不改默认键，但没有解决发现性问题：用户不知道如何取回队列。

**K-5 `Ctrl+O` 一义多指。**
`04-tui-input.md:53`：现有 `Ctrl+O` 只展开 / 收起工具输出；计划新增独立 transcript overlay 也用 `Ctrl+O`。同时 `05-tui-render.md:30` 把工具输出折叠 / 展开也记为 `Ctrl+O`。没有上下文区分就会互相覆盖。

**K-6 Esc / ModalArbiter 的取消语义。**
主题预览的 Esc 是回滚，审批的 Esc 是关闭 / 拒绝，问题视图的 Esc 可能是跳过，面板的 Esc 是返回。ModalArbiter 能排队，但没有定义“同一个 Esc 在不同栈层的语义”和“危险动作是否允许 Esc 直接通过”。

**K-7 没有键位冲突矩阵、分层与诊断。**
`04-tui-input.md:7` 说“非法键位静默丢弃、冲突只计算不展示”。计划提出 `keybindings.json` 的 layers / chords / diagnostics，但没有定义：保留键、应用层 / 编辑器层 / 模态层优先级、冲突时的可视化、每平台差异、运行时“为什么这个键没生效”的诊断。参考 codex 把冲突验证放在 `keymap.rs:1862-1863,2251,3223-3229`，把非法键 / 重复修饰键 / chord 拒绝放在 `tui_keymap.rs:646-654,715-722` 与 `tui_keymap_chord_tests.rs:71-88`；这比自己发明一套更稳。

**K-8 审批快捷键有误触风险。**
如果“接受 / 拒绝”是单键（或 Enter 默认接受），用户可能在滚动时误操作。审批需要明确焦点、默认焦点在安全侧、二次确认或 hold-to-confirm，且不能通过快捷键绕过 token。

**K-9 平台差异没有验证。**
Ctrl / Cmd / Option / Alt、终端对 Shift+Enter、Kitty keyboard protocol、Windows Terminal 的差异都会改变键位。旧计划只列“平台相关键”，没有测试矩阵。

**K-10 没有键位回归测试。**
没有“保留键不可覆盖”“应用层优先于编辑器层”“chord 的第一击不能触发单键动作”“冲突时给出可读错误”等测试。

### 3.5 可达性（P0）

**A-1 屏幕阅读器只有环境变量。**
`04-tui-input.md:7` 说读屏 / 减动效只能靠环境变量。没有自动探测、`--screen-reader`、设置项、以及线性布局顺序。参考 gemini 的 `ScreenReaderAppLayout.tsx:21-47` 把 Notifications、Footer、MainContent、Dialog、Composer 按线性顺序摆放，宽度 90%；codex 的 `screen_reader.rs:1-5,43-95` 做一次性探测并把动画默认关掉（450ms 超时、持久化标记）。Kiana 需要同样的“自动探测 + 显式开关 + 线性布局 + 禁用动画”。

**A-2 颜色是唯一状态载体。**
diff 的增删、acceptance 的 Passed / Failed、fact 的 Current / Stale、风险提示、审批危险级别，都可能只用颜色。色盲用户无法区分。必须有符号、文字、图案或位置差异。

**A-3 没有色盲 / 无颜色主题。**
`05-tui-render.md:5` 明确缺色盲 / ANSI 主题；`ThemePicker.tsx:123-126` 提供 dark / light colorblind-friendly 选项，gemini `theme-manager.ts:13-14,128-129` 提供 GitHubDark/LightColorblind，`no-color.ts:11-27` 提供全空颜色 token 的 no-color 主题。旧计划只有 dark / light / system / 自定义，不够。

**A-4 自定义主题 token 校验是静默的。**
`05-tui-render.md:116-125` 指出自定义主题 token 校验静默；用户可以写出低对比度或缺失 token 的主题，UI 不告诉。需要对比度检查、缺失 token 继承、可见警告。

**A-5 风险提示 3 秒不可达。**
`05-tui-render.md` 的独有能力提到审批风险提示 3 秒；屏幕阅读器用户可能还没听完就消失，认知障碍用户也无法暂停。需要可配置、可暂停、可重读、不依赖超时。

**A-6 键盘焦点与焦点陷阱。**
模态、面板、审批、问题之间的 Tab / Shift+Tab / 方向键焦点没有统一定义；没有“关闭后焦点回到哪里”的规则；没有跳过导航。屏幕阅读器与键盘用户会被困住。

**A-7 减动效没有覆盖所有动画。**
即便有 reduce motion 开关，流式光标、进度条、diff 动画、通知滑入等是否遵守没有验收。需要“所有动画可关，状态仍可读”。

**A-8 OSC 9 / 9;4 / 7501 的可达性。**
终端通知与进度条对屏幕阅读器不一定可读；需要文本替代与可查询的状态，而不是只发 OSC。

**A-9 没有可达性测试。**
没有线性化输出断言、颜色对比度测试、无颜色快照、键盘走查、焦点回归。

### 3.6 国际化（P1）

**I-1 通知正文硬编码中文。**
`05-tui-render.md:120` 指出 `events.rs:113` 是“回合完成”，`:248-257` 是“后台任务 …”。项目有 `ui.locale` 与 i18n 框架，但事件正文绕过它。用户切换语言后会看到中英混杂。

**I-2 命令 / 帮助 / 面板文案没有全部走 i18n。**
命令名可以是英文稳定标识，但 description、empty state、错误、诊断、审批按钮、风险提示必须可翻译。旧计划只把 i18n 当作已有能力，没有把新命令的文案纳入验收。

**I-3 没有 locale 白名单与回退策略。**
需要定义支持的语言、默认语言、缺失键回退、复数规则、日期 / 数字格式。`kiana-json` 的稳定数字格式与 UI 的本地化格式必须分开，不能为了显示本地化而改变协议字节。

**I-4 没有 bidi / ANSI 注入防护。**
模型输出、工具输出、diff、审批载荷都可能包含双向控制字符或 ANSI 转义。19 D10 明确要求反 bidi / ANSI；旧计划的渲染没有统一处理。审批载荷尤其危险：攻击者可以用 bidi 把危险命令显示成安全命令。

**I-5 CJK 宽度影响截断与对齐。**
表格、状态行、diff gutter、审批卡都需要 CJK 宽度计算；旧计划没有相关测试。

**I-6 没有翻译键的测试。**
没有缺失键检测、长文案布局测试、伪本地化（pseudo-locale）测试、RTL 测试。

**I-7 用户内容不能被翻译。**
Work 目标、回执、证据、代码、路径必须原样显示；UI 文案才翻译。旧计划没有区分。

### 3.7 性能（P1）

**P-1 长 transcript 没有虚拟化设计。**
旧计划的 full-screen 模式有搜索索引，但没有高度缓存、测量锚点、宽度变化失效、GC。参考 `VirtualMessageList.tsx:71-73` 明确：宽度变化必须让高度缓存失效，否则滚动回看会黑屏；`:132-172` 用测量锚点与 WeakMap 缓存。Kiana 的长会话需要同样的机制，否则 1000+ 回合会卡顿或占满内存。

**P-2 大 diff 是急加载。**
21 种语言急加载语法高亮；没有按 hunk 保持解析状态、没有预览行数上限、没有宽度缓存上限、没有“只渲染可见 hunk”。参考 codex `diff_render.rs:24-30` 按 hunk 保持 syntect 状态并硬换行，`:371-389` 有带 `preview_lines` 的 bounded preview；ClaudeCode `StructuredDiff.tsx:87-90` 把缓存限制为 4 个宽度变体。旧计划只加语法 / 词级 / 上下文行，没有这些边界。

**P-3 流式 Markdown 每帧解析没有预算。**
已有的未闭合围栏裁剪是优点；但没有每帧 token / 时间预算、没有增量解析、没有“长代码块延迟高亮”。流式输出时 CPU 飙高会直接影响输入延迟。

**P-4 粘贴与图片没有资源上限。**
粘贴存储有 sha256、0600、原子 rename、清理，这是好的；但没有磁盘配额、单文件上限、总容量、清理失败处理。图片复制 / 缩放 / 转码可能阻塞 UI，旧计划只复用 `images.autoResize`。

**P-5 队列批量出队没有上限。**
一次合并大量队列项会导致编辑器卡顿、光标错位、附件内存暴涨。需要上限、分页、进度与可取消。

**P-6 通知没有背压。**
如果每个 Work 事件都触发通知，27 的 outbox / 去重 / 合并 / 升级会承压；旧计划只有 OSC 9，没有背压与合并策略。

**P-7 没有性能验收。**
没有“10k 回合滚动 60fps”“10k 行 diff 首屏 < 200ms”“resize storm 不 OOM”“粘贴 10MB 不阻塞输入”之类的预算与基准。参考项目的测试可以借鉴方法，但不能直接给出 Kiana 的数字。

### 3.8 多端一致性（P0）

**M-1 只有 `--json`，没有状态同步协议。**
`WP15-AC03` / `AC04` 把 headless JSON 当作多端能力；但 JSON 是一次性快照，没有 seq、没有增量、没有订阅、没有断点续传。`00-OVERVIEW.md:449` 要求 protocol v3 从账本读、不做乐观 UI、能表达 Unknown / Unverified；旧计划没有协议层。

**M-2 没有焦点单写者。**
多端同时操作时，谁拥有 active_focus？旧计划没有 lease，也没有“迟到结果不抢焦点”。03 规定 focus 单写者 lease，`view_pin` 仅本地；迟到的结果进收件箱，不改变前台（03）。

**M-3 没有 read-your-writes。**
用户在一个客户端批准后，另一个客户端必须能读到同一决定；旧计划没有 decisionSeq / CAS，也没有快照 watermark。

**M-4 没有客户端身份。**
24 D7 要求每个真实入口注册 client、独立凭据绑定 principal，daemon 不继承登录态；旧计划的 `sessionId` 不能承担这个角色。

**M-5 没有按接收者投影 / 脱敏。**
不同 principal 看到的 Work、证据、审批载荷可能不同；27 D8 要求 per-recipient projection / redaction。旧计划默认所有输出对所有人一样。

**M-6 没有 per-principal ack 水位。**
一个客户端看过不等于另一个客户端看过；27 D9 需要 per-principal ack watermark。旧计划只有“通知已发”。

**M-7 没有禁止乐观 UI 的约束。**
`00-OVERVIEW.md:449` 明确“不做乐观 UI”。旧计划没有这条，容易在提交后立刻把状态改成“完成”。

**M-8 审批 token 的单次性与多端并发没有 UI。**
19 D6 的 decisionSeq CAS、deny-wins 需要 UI 显示“你的决定已被另一端的决定取代”。旧审批卡没有这个状态。

**M-9 没有多端一致性测试。**
没有 snapshot + delta 重放、重复、乱序、断线重连、read-your-writes、并发审批的测试。

### 3.9 离线 / 重连（P0）

**O-1 没有离线状态。**
旧计划假设在线。需要：离线只读、最后同步时间、数据可能过期、哪些操作被禁用。

**O-2 传输失败被当成 agent 失败。**
OpenHands 的 grace period 明确区分 transport 与 agent；旧计划没有这个区分。

**O-3 没有待同步写入队列。**
离线时的审批、回答、焦点切换、草稿如何处理？需要 outbox、幂等键、冲突提示、重放。

**O-4 没有从 cursor 重放。**
opencode 的 event stream 设计用 per-subscriber cursor，慢订阅者溢出时给明确信号，且不阻塞健康订阅者（`event-stream-architecture.md:43,62,72,86,132,221-222`）。旧计划没有 cursor。

**O-5 审批 token 在离线期间过期。**
需要 Expired / Invalidated 状态与重新询问；不能恢复后静默执行。

**O-6 通知没有重试与 ack。**
27 D1/D2/D9：同事务 outbox、重试抖动、ack 水位；旧计划只有 OSC 9。

**O-7 深链在打开时解析。**
27 D7 要求版本化深链在打开时解析；旧计划没有深链。

**O-8 没有 stale claim / repair。**
04 D10 的 lease、epoch、StaleClaim 与 03 的 RepairRequired 都没有进入 UI。

**O-9 没有断线测试。**
没有网络断开 / 恢复、daemon 重启、审批过期、通知重试、cursor 溢出、重复投递的测试。

### 3.10 测试方法缺失（P0）

**T-1 已有的好测试。**
insta 快照、`/session` 与 `/diff` 的 golden、headless 表驱动、固定 JSON 键序，这些应保留。问题在于覆盖面。

**T-2 布局矩阵。**
缺 40x15、80x24、120x40、CJK、长路径、长命令、放大字号、窄 diff、无颜色、色盲模拟的快照。

**T-3 键位矩阵。**
缺保留键、层优先级、chord 第一击、冲突展示、平台差异、非法键诊断的测试。参考 codex 的 `keymap.rs:3223-3229` 与 `tui_keymap_chord_tests.rs:71-88` 是直接可借的测试形态。

**T-4 可达性。**
缺线性化输出断言、屏幕阅读器标签、焦点顺序、对比度、无颜色快照、键盘走查。

**T-5 国际化。**
缺缺失键、locale 矩阵、长文案、RTL、bidi / ANSI 注入、CJK 宽度测试。

**T-6 性能。**
缺长 transcript、大 diff、resize storm、粘贴大文件、图片、队列批量、通知风暴的基准与回归门槛。

**T-7 状态机与权限。**
缺 Approval Center 队列状态机、AcceptanceGate 三态、Inbox 排序与 fold、lease / epoch、token 单次性、decisionSeq CAS、deny-wins、Unverified 不晋升的模型测试。

**T-8 多端一致性。**
缺 snapshot + delta 重放、重复 / 乱序、断线重连、read-your-writes、并发审批、per-recipient 投影。

**T-9 故障注入。**
缺 daemon 崩溃前后、写盘 ENOSPC、配置损坏、通知失败、账本不可读、证据缺失、时钟偏移、网络抖动的测试。

**T-10 安全。**
缺 ANSI / bidi 注入、secret 泄露、完整载荷披露、审批 principal 伪造、深链伪造、恶意主题 / 图片 / Markdown 的 fuzz。

**T-11 Work 语义。**
缺“UI 不能写 Accepted / Rejected”“agent 自述不能显示完成”“Unverified 仍然显示 Submitted”“过期事实不可用于当前结论”的负向测试。这些比任何布局快照都重要。

**T-12 参考项目的测试方法可借，语义不可借。**
codex 的窄屏快照、keymap 冲突测试、screen reader 探测测试；gemini 的键位冲突测试；opencode 的 cursor 测试；AG-UI 的 resume 过期测试；这些是方法参考。它们都没有 Work 验收语义，不能作为 Kiana 的真相标准。

### 3.11 贯穿性问题：真相与状态语义（P0）

**TR-1 没有 fact / assumption / unverified 三态。**
15 D2 要求回执每条陈述三态。旧 UI 只有一个“结论”区域，模型说什么就显示什么。

**TR-2 没有适用 revision。**
15 要求回执绑定适用版本；旧 UI 的 diff、工具卡片、结论没有 revision。用户无法知道“这个结论是针对哪个提交 / 哪个工作区状态”。

**TR-3 没有证据定位。**
15 D3 的内容寻址证据在旧计划中不存在。用户只能相信 transcript。

**TR-4 没有验收状态。**
16 D5 的 Passed / Failed / Unverified 与 `Submitted` 出口在旧计划中不存在；“完成”最多是 agent 自述。

**TR-5 没有预算。**
11 的 `BudgetLedger` 不在 UI 中；用户看不到剩余预算、降级、停止原因。

**TR-6 agent 声明等于完成。**
`05-tui-render.md` 的子 agent 面板、Todo 完成、通知“回合完成”都把 agent 的声明当作最终状态。27 D3 明确：TUI 最多显示 Accepted，不能替验收门宣称完成。

**TR-7 这比“界面不好看”严重。**
一个缺少功能的界面会让用户多操作几次；一个把 Unverified 显示成完成、把旧事实显示成当前事实的界面会让用户做错决定。旧计划的首要问题不是视觉，而是**它会自信地显示错误的确定性**。

---

## 4. 本地参考项目中更好的做法

以下路径均相对 `/home/ctyun/code/kiana/reference_project/`。只列实际打开或搜索到的位置；每个引用后面的“边界”说明为什么不能整段照搬。

### 4.1 注意力、收件箱与返回视图

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| IA-2 / IA-6 注意力没有键控与合并 | `ClaudeCode/src/context/notifications.tsx:7-22` | 通知有稳定 `key`、`invalidates`、`priority`、`timeoutMs`、`fold`；同 key 可合并，被失效的通知立即清除 | 用作 `InboxItem` 的投影技巧：同 `(work_uid, kind, subject_key)` 合并、失效旧项；但 Work 的优先级 / deadline / obligation 必须来自 04 D7，不能照搬 toast 的 low/medium/high |
| IA-2 没有“哪些事项在等我” | `gemini-cli/packages/cli/src/ui/utils/pendingAttentionNotification.ts:17-45` | 为 ask_user、工具确认、命令确认、认证、文件系统、扩展、循环检测等生成带 key 的待处理注意力项 | 借鉴“每类注意力有稳定 key 与来源”的做法；Kiana 的 ACT / ASK / DEFER 与 `on_silence` 比它更严格，不能只用权限确认模型 |
| IA-2 离开再回来没有固定视图 | `ClaudeCode/src/hooks/useAwaySummary.ts:80-110` | 终端失焦后延迟生成“离开期间发生了什么”，重新聚焦时取消；用 focus 状态驱动 | 借鉴 focus / blur 的检测与取消；但 Kiana 的 `ReturnView` 必须零模型调用、由账本派生（03），不能用 LLM 摘要代替 |
| IA-3 没有 Worker 活动视图 | `ClaudeCode/src/components/TaskListV2.tsx:107-131` | 按 teammate 汇总当前活动、完成数、仍运行的成员，并把连续 search/read 折叠成摘要 | 可用于 Work 卡片里的 Worker 活动摘要；但它的 `completed` 是 agent 声明，Kiana 必须改成回执 / 验收状态，不能用“completed”冒充 Accepted |
| IA-2 / 交接 / 中断 | `ag-ui/docs/concepts/interrupts.mdx:68-103` | Interrupt 有 `id`、`reason`、`toolCallId`、`responseSchema`、`expiresAt`、`subagentRunId`；resume 用 `{interruptId,status,payload}`，过期 resume 报错 | 适合 Ask / 跨端恢复的协议形态；Kiana 还要加 `InboxItem` 的 obligation、priority、fold、ack；不能把 interrupt 当成完整收件箱 |

### 4.2 空态、错误态、断线与恢复

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| ST-1 空态装饰过度 / 无上下文 | `codex/codex-rs/tui/src/bottom_pane/empty_state_policy.rs:4-16` | 只有普通 composer 在真正空的新线程显示装饰；其他视图保持无装饰 | 用于“空态只在真正空时出现”；Kiana 还要区分“没有 Work”“都处理完了”“账本不可读”“焦点需修复” |
| ST-5 断线被当成失败 | `OpenHands/src/hooks/use-connection-error-grace-period.ts:4-5,12,26-30` | 30 秒后才提示“reconnecting”，60 秒后才提示可重试；注释明确“Lost transport is not evidence that the agent failed” | 直接借鉴状态分层与文案；Kiana 还要显示“只读 / 数据可能过期 / 待同步” |
| ST-5 多通道状态被合并 | `OpenHands/src/hooks/use-unified-websocket-status.ts:7-29` | 区分主连接与 planning 连接，避免某个短暂重连把整体状态报成断线 | 用于 Work 的多个事件通道（ledger / notifications / focus）；状态行不能因为一个通道重连就显示整体失败 |
| ST-9 daemon 恢复默认不安全 | `codex/codex-rs/tui/src/daemon_recovery_tests.rs:11` | 恢复需要显式 restart，默认动作是 cancel | 直接用于 RepairRequired / daemon 重启卡；Kiana 还要加“不重放已产生副作用的动作” |
| ST-5 / O-4 事件流重连 | `opencode/specs/v2/event-stream-architecture.md:43,62,72,86,132,221-222` | 每个订阅者有 cursor；慢订阅者溢出有明确信号；不阻塞健康订阅者；重连不静默丢事件 | 用于 Work 事件流的 per-client cursor / overflow / reconnect；Kiana 的账本事件必须可 replay，且要绑定 watermark |
| M-9 列表游标没有契约 | `opencode/packages/protocol/test/session-cursor.test.ts:5` | 用测试锁定“SessionsCursor 是 canonical session list cursor” | 借鉴“游标类型有契约测试”；Kiana 的 portfolio / inbox 都需要稳定游标与排序 |

### 4.3 窄终端与小窗口

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| N-3 标签溢出 | `codex/codex-rs/tui/src/sidebar_tab_strip.rs:1-4,68-98` | 空间不足时保持选中 tab 可见，左右显示溢出箭头，右侧预留 add 按钮 | 直接用于 `/help`、设置、主题、Work 详情 tab；Kiana 还要保证溢出时键盘可达 |
| N-5 diff 窄屏 | `ClaudeCode/src/components/StructuredDiff.tsx:54-60` | gutter 会吃掉整个宽度时退化为单栏，避免 `sliceAnsi` 返回空内容 | 用于 diff 渲染；Kiana 的默认必须字节兼容，回退只在显式条件触发 |
| P-2 diff 宽度缓存 | `ClaudeCode/src/components/StructuredDiff.tsx:87-90` | 每个 hunk 的渲染缓存最多保留 4 个宽度变体，resize 不会无限累积 | 直接用于 Kiana 的 diff 缓存；上限数值可按 Kiana 的测量调整 |
| P-2 大 diff 预览 | `codex/codex-rs/tui/src/diff_render.rs:24-30,371-389` | 按 hunk 保持语法状态、按可用宽度硬换行；提供带 `preview_lines` 的 bounded preview | 用于大 diff 的“先预览、再展开”；Kiana 还要有 `/diff` 安全上限与取消 |
| N-1 / N-4 完整审批 | `codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs:340,562-566,760-773` | 提供 open fullscreen；展示完整命令而不是截断；快捷操作与列表导航分离 | 用于完整载荷披露；Kiana 还要加 SecretUse、principal、TTL、decisionSeq，不能只做一张卡 |
| N-2 问题视图的滚动与自由文本 | `codex/codex-rs/tui/src/bottom_pane/async_questions/options.rs:44-60`、`.../render.rs:68-92` | 滚动选项视口不改变已选答案；notes / free-text 有独立焦点与提示 | 用于 04 的 1–3 问、2–5 选项、自由文本；Kiana 还要有静默四态与 `on_silence` |

### 4.4 键位冲突与可发现性

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| K-7 没有冲突矩阵 | `codex/codex-rs/tui/src/keymap.rs:1862-1863,2251,3223-3229` | `RuntimeKeymap` 构造时验证冲突 / chord 冲突；测试用 `expect_conflict` 锁定错误信息 | 直接借鉴“启动即验证 + 可读错误 + 冲突测试”；Kiana 还要定义应用 / 编辑器 / 模态层的优先级 |
| K-7 非法键静默丢弃 | `codex/codex-rs/config/src/tui_keymap.rs:646-654,715-722`；`tui_keymap_chord_tests.rs:71-88` | 反序列化时归一化别名；拒绝非法键、重复修饰键、过长 chord、无效第二击 | 用于 `keybindings.json` 的诊断；注意该模块注释明确“冲突验证不是它的职责”（`tui_keymap.rs:10-16`），不要把两件事混在一起 |
| K-2 / K-3 冲突靠人肉避免 | `gemini-cli/packages/cli/src/ui/key/keyBindings.test.ts:129-132` | 用测试记录“为什么选 Ctrl+Shift+Z 而不是 Ctrl+Y”：避免与 YOLO 冲突 | 借鉴“冲突决策有测试与注释”；Kiana 需要自动冲突检测，而不是只靠注释 |
| K-7 键位不可发现 | `codex/codex-rs/tui/src/bottom_pane/shortcut_overlay.rs:1-4` | 快捷键指南由运行时绑定生成，按动作分组；空间不够时显示完整动作列表 | 用于 `/hotkeys` 与状态行提示；Kiana 还要显示当前层 / 被覆盖的键 |
| N-8 窄屏键位界面 | `codex/codex-rs/tui/src/snapshots/codex_tui__keymap_setup__tests__keymap_picker_narrow.snap:3,8`；`..._action_menu_responsive.snap:5` | 78 列 picker 快照与 48 列 responsive 快照 | 直接借鉴“窄屏键位界面也有快照”的测试方法 |

### 4.5 可达性与国际化

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| A-1 读屏布局 | `gemini-cli/packages/cli/src/ui/layouts/ScreenReaderAppLayout.tsx:21-47` | 线性顺序：Notifications → Footer → MainContent → Dialog → Composer；宽度 90% | 直接用于屏幕阅读器模式的主布局；Kiana 的审批 / 收件箱 / 证据也要按线性顺序可读 |
| A-1 读屏探测 | `codex/codex-rs/tui/src/screen_reader.rs:1-5,43-95` | 一次性 host probe，450ms 超时；探测到读屏且用户未配置动画时默认关动画；持久化检测标记 | 直接借鉴“自动探测 + 显式偏好优先 + 检测失败不阻塞”；Kiana 还要提供 `--screen-reader` 与设置 |
| A-3 色盲主题 | `ClaudeCode/src/components/ThemePicker.tsx:123-126`；`gemini-cli/packages/cli/src/ui/themes/theme-manager.ts:13-14,128-129` | 提供 dark / light colorblind-friendly 主题，并在选择器中可见 | 用于 Kiana 主题集；不能只换色，还要给状态加符号 / 文本 |
| A-3 无颜色主题 | `gemini-cli/packages/cli/src/ui/themes/builtin/no-color.ts:11-27` | 全空颜色 token 的 ansi 主题，靠文本与结构表达 | 用于 `NO_COLOR` / 色盲 / 低对比场景；Kiana 需要验证无颜色下 diff、验收、diff 仍可读 |
| I-1 / I-2 文案国际化 | `goose/ui/desktop/src/components/ToolApprovalButtons.tsx:8-26,109-142` | 所有按钮文案通过 `defineMessages` + `intl.formatMessage`，带 message id 与默认文案 | 借鉴“UI 文案必须有 message id”的纪律；Kiana 的 `events.rs` 硬编码中文必须清理，协议文本保持 locale 无关 |
| A-9 / I-6 缺测试 | 上述参考项目的快照与测试本身 | 把窄屏、读屏、键位冲突作为快照 / 单测对象 | 借鉴测试形态；不要照搬它们的 Work 语义（它们没有） |

### 4.6 长 transcript、长列表与性能

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| P-1 高度缓存 | `ClaudeCode/src/components/VirtualMessageList.tsx:71-73` | 宽度变化必须让高度缓存失效，否则滚动回看会黑屏 | 直接用于 Kiana full-screen transcript；Kiana 还要有“压缩后重建”的锚点 |
| P-1 测量锚点 / GC | `ClaudeCode/src/components/VirtualMessageList.tsx:132-172` | 单一测量锚点；WeakMap 按消息对象缓存，压缩 / 清空后自动 GC | 用于长会话虚拟化；Kiana 的消息可能被账本投影裁剪，需要 source-backed rebuild |
| P-1 / resize | `codex/codex-rs/tui/src/transcript_reflow.rs:1-13` | 终端拥有已写出的行；宽度变化时以内存中的 transcript cells 为源清屏重放；流式期间请求最终重放 | 直接借鉴“resize 修复由源重建”；Kiana 还要避免与账本事件顺序冲突 |
| P-2 语法状态 | `codex/codex-rs/tui/src/diff_render.rs:24-30` | 每个 hunk 作为整体高亮，保留多行字符串 / 块注释状态；按宽度硬换行且保留样式 | 用于大 diff；Kiana 默认关闭语法高亮时必须字节兼容 |
| T-2 / N-8 多尺寸快照 | `codex/.../snapshots/...keymap_picker_narrow.snap:3,8`；`...action_menu_responsive.snap:5` | 同一组件在 78 / 48 列都有快照 | 直接用于 Kiana 的布局矩阵；还需 40x15、CJK、无颜色 |

### 4.7 多端与离线

| 弱点 | 参考位置 | 更好的做法 | 对 Kiana 的用法与边界 |
|---|---|---|---|
| M-1 / O-4 | `opencode/specs/v2/event-stream-architecture.md:43,62,72,86,132,221-222` | 每个订阅者独立 cursor；慢订阅者溢出是显式信号；健康订阅者继续；重连不静默丢事件 | 用于 Work 事件流与客户端同步；Kiana 的账本事件必须可 replay 且绑定 watermark |
| M-1 / 中断恢复 | `ag-ui/docs/concepts/interrupts.mdx:68-103,126-141` | `interruptId` 跨 run 关联；resume 幂等；`expiresAt` 过期报错；无法关联的 id 报错 | 用于跨端 Ask / 审批恢复；Kiana 还要有 `decisionSeq`、token 单次性、principal 绑定 |
| ST-5 / O-2 | `OpenHands/src/hooks/use-connection-error-grace-period.ts:12,26-30` | 传输断开不等于 agent 失败；分阶段提示重连 / 可重试 | 直接用于离线状态文案；Kiana 还要显示数据新鲜度与待同步写入 |
| M-9 / O-9 | `opencode/packages/protocol/test/session-cursor.test.ts:5` | 游标契约有测试 | 用于 portfolio / inbox / event stream 的游标测试；Kiana 需要多端重放测试 |

### 4.8 参考项目没有的东西（禁止硬套）

以下对象在 `reference_project` 中没有找到对应实现，不能从参考项目“抄一个说法”：

- Work 账本、`work_uid`、WorkHeader、work portfolio / watermark / `ReadGap`；
- `Receipt` 的三态陈述与内容寻址证据库；
- `AcceptanceKey`、`VerificationRecord`、三态验收、TTL、`stale_unverified`；
- `DispatchContract`、PM 的 10 动作封闭集、`SituationPacket`、Sub-PM depth 1；
- `BudgetLedger` 的整数 microdollars 与派工准入；
- `CompileReport` 与事实版本图；
- `InboxItem` 的 obligation 排序 / fold / snooze / 多端 ack；
- Approval Center 的 `decisionSeq` CAS、deny-wins、单次 token、principal 绑定；
- 记忆候选审批；
- `ForegroundSnapshot` / `ForegroundDelta` 与 focus lease。

这些必须按 `/tmp/kplan/work-design/modules/` 的设计自研。参考项目只能提供交互与工程手法，不能提供 Work 的权威语义。

---

## 5. 值得保留的部分

### 5.1 直接保留

1. **`kiana-json` 的稳定输出纪律**：命令的机器可读输出、固定键序、数字格式、NaN→null / unknown。`WP15:AC04-AC08` 与 DoD 对 `kiana-json` 的要求应原样保留。
2. **headless 分发矩阵**：Text / Unsupported / Prompt / Host 四种策略、stdout / stderr / 退出码、未知斜杠透传、`/work list` 不变。`AC03` 是良好的契约测试素材。
3. **命令元数据单一真源与两页 `/help`**：`AC01` / `AC02`；避免命令表、帮助、补全三处漂移。
4. **兼容性硬约束**：默认 diff 字节不变、旧 `/session` `/diff` golden 不变、不升级依赖、不改 RPC serde 字段顺序。这些约束应保留。
5. **粘贴存储**：sha256 命名、0600、原子 rename、清理、附件恢复（`AC16`）；这些是安全与可靠性基础。
6. **图片进入 `PromptOptions.images`** 与 `[Image #n]` 呈现（`AC17`）；不要只写临时路径。
7. **队列批量出队**：文本 / 顺序 / 光标 / 附件恢复、空队列 no-op（`AC13` / `AC14`）；这是输入体验的实质改进。
8. **diff 的默认兼容 + 可选语法 / 词级 / 上下文**（`AC18`）；diff 安全上限也应保留。
9. **主题预览 / 应用 / 回滚**（`AC19`）；但必须解决 `Ctrl+T` 冲突，并补色盲 / no-color / 对比度。
10. **statusLine 的信任门与超时**（`AC20`）：命令型 statusLine 要过项目信任、超时、输出截断与注入防护；这些是正确方向。
11. **`/context` 未知不显示 0%**、**`/doctor` 的 ok / warn / fail**、**`/autocompact` 非法参数不写**、**损坏配置不静默覆盖**：这些负向 AC 值得保留并扩展到 Work 对象。
12. **统一诊断形状** `{source,path,field,severity,message}`、`keybindings.json` 的 schema / version / layers / chords / diagnostics（`04-tui-input.md:116-185`）；方向正确，需补冲突矩阵与平台验证。
13. **屏幕阅读器 / 减动效 / OSC 133 / OSC 7501 / 终端能力检测 / i18n 框架**：已有能力应保留并纳入新 UI 的验收。
14. **审批风险提示、Ctrl+Enter、ModalArbiter**：现有交互资产应保留，但要接入 Approval Center 的 token / 队列 / deny-wins，而不是独立卡片。
15. **insta 快照、golden、`/hotkeys`、全屏 transcript 搜索、扩展 footer / title**：保留。
16. **“可抄来源”的 `file:line` 证据纪律与开放问题透明化**：这是三份旧文档最值得继承的工作方法；新计划也应保持“只引用实际打开的来源”。

### 5.2 保留但必须改造

1. **`/work` 只读面板** → 扩成 Work 前台：focus、ReturnView、收件箱、证据下钻、RepairRequired；只读但必须展示 Unknown / Unverified / stale。
2. **`/agents`** → 从资源列表改成派工准入 / Worker 容量 / permission ceiling / principal 视图。
3. **`/tasks`** → 从后台任务列表改成 Run / 工具进程视图，Work 组合交给 portfolio。
4. **审批卡** → Approval Center 的客户端：完整载荷、token、TTL、decisionSeq、deny-wins、principal、SecretUse。
5. **通知** → 27 outbox + 04 分级；OSC 9 只是投递通道之一，不是通知系统。
6. **statusLine** → 会话条目可以留，Work 真值必须来自账本与验收门；不能显示模型自述的 done。
7. **队列** → 会话输入队列可以留，但不能冒充 Work 收件箱；队列项要带 Work 归属。
8. **Todo 面板** → 并入 06 计划 DAG；不做独立 todo 状态，不做独立 TodoWrite 工具。
9. **子 agent 嵌套 transcript** → 改成 child Work / Sub-PM 卡片 + 回执 + 证据；PM 不读 worker transcript。
10. **粘贴 / 图片阈值** → 保留功能，补上限、配额、阻塞与清理失败处理。
11. **键位 / 主题 / statusLine 的配置** → 保留 schema 方向，补分层、冲突矩阵、可达性、色盲、no-color。

### 5.3 应删除或停止使用

1. `WorkGraph` / `WorkGraphSet` 作为 Work 组合与 UI 列表的语义（28 D11 明确不复用）。
2. `accept` / `reject` 按钮直接改 Work 状态；只有 AcceptanceGate 能写 `Accepted` / `Rejected`。
3. “子 agent 实时嵌套 transcript”作为主视图；替换为回执 + 证据 + 验收。
4. TodoWrite + 独立 Todo 面板 + `Ctrl+T` Todo 快捷键；并入 06 计划图。
5. AllowOnce / AlwaysAllow / Reject 的三按钮审批模型；替换为单次 token + 队列状态机。
6. “回合结束 = 事情完成”“后台任务完成 = Work 完成”“agent 说 completed = Accepted”。
7. `--json` 作为多端能力的全部；替换为 snapshot + delta + cursor + focus lease。
8. 通知 `enabled` 布尔 + OSC 9 作为通知系统；替换为 outbox + 分级 + ack。
9. 硬编码中文通知正文；替换为 i18n 资源。
10. 没有 Work 归属的 `/status`、`/cost`、`/context`、`/usage` 作为最终状态视图；保留为会话指标，但必须挂到 Work 上下文。

### 5.4 重做优先级（只作为审计结论，不是排期承诺）

- **P0-1**：Work 前台 + ReturnView + Inbox + 证据下钻 + RepairRequired（03 / 04 / 15 / 16）。
- **P0-2**：AcceptanceGate 三态与“UI 不能宣称完成”的负向测试（16 / 27 D3）。
- **P0-3**：Approval Center 的队列 / token / decisionSeq / deny-wins / full payload（19）。
- **P0-4**：多端 `ForegroundSnapshot` / `ForegroundDelta` / focus lease / cursor（03 / 24 / `00-OVERVIEW.md:449`）。
- **P1-1**：键位冲突矩阵、可达性线性布局、色盲 / no-color、窄屏矩阵。
- **P1-2**：离线 / 重连 / 审批过期 / 通知 ack。
- **P2**：主题、diff、statusLine、粘贴、图片等外壳打磨（旧计划的大部分内容放在这里）。

旧计划不是“全部作废”，而是**层级放错了**：它把大量精力放在 P2 的外壳，把 P0 的 Work 真相、验收、注意力、多端全部留空。正确的做法是保留其工程细节，把它们重新挂到 Work 前台的骨架上；先让 UI 不撒谎，再让 UI 好看。

---

## 附录：本审计实际使用的主要证据

### 旧计划

- `/tmp/kplan/plan/WP15-commands-tui.md`：全文；AC01–AC20、S1–S13、out of scope、开放问题。
- `/tmp/kplan/feature-gap/04-tui-input.md`：能力表、现有问题、配置建议、独有能力。
- `/tmp/kplan/feature-gap/05-tui-render.md`：能力表、现有问题、配置建议、独有能力。

### Work 设计

- `/tmp/kplan/work-design/00-OVERVIEW.md:437,443,449-452`。
- `modules/03-conversation-focus.md:124,172-178,240`。
- `modules/04-human-attention.md` D2/D5/D6/D7/D8/D9/D10/D11/D13。
- `modules/05-pm-orchestrator.md:156-164`（D2 封闭动作集）。
- `modules/15-receipt-evidence.md` D2/D3。
- `modules/16-acceptance-gate.md` D5/D14。
- `modules/19-approval-center.md` D6/D7/D10。
- `modules/24-identity-continuity.md` D6–D10。
- `modules/27-notification-delivery.md` D1/D2/D9。
- `modules/28-work-portfolio.md:294-306`（D11/D12）。
- `modules/12-context-compiler.md` D12；`modules/17-memory-rag.md` D2/D4。

### reference_project

所有引用均已在第 4 节列出，路径相对 `/home/ctyun/code/kiana/reference_project/`。没有引用的项目内容，本审计不声称读过。
