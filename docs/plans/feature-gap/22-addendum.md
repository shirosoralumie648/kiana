# 补充：各小节未覆盖的功能项

> 审计对象：`/home/ctyun/code/kiana`（只读审计，未运行 cargo / build / test）。
> 参照列基于 2026-11-25 可查到的 Claude Code / Codex 官方文档与公开行为；未公开或不确定处标注「参照细节待确认」，不臆造。
> 本节是 01–21、23、24 各小节之后的查漏补缺：只收录「Claude Code 或 Codex 有、且上述小节表格均未单列」的功能与子能力；已被各小节覆盖的项不重复，归属见「与既有小节的分工」。

## 现状

把 23 份小节报告（01–21、23、24）与关键词表逐一对照后，仍有一批**两个参照实现已有、Kiana 没有任何小节单列**的功能，共 23 项，集中在五处：

1. **模型可调用的交互/通知工具**：Claude Code 的 AskUserQuestion、PushNotification、SendUserFile、EndConversation、WaitForMcpServers 与 Workflow 都不在 8 个内建工具里（`crates/kiana-tools/src/index.rs:136-152`）。Kiana 并非从零：TUI 里已有完整的 AskUserDialog（单选/多选/文本/是-否），但它只有测试调用方；OSC 9 桌面通知已实现，但没有模型工具；Work 有声明式 stage，但没有模型可编排的动态 workflow。这组缺口主要是「已有 UI/运行时，缺工具定义与调用链」。
2. **会话内调度与多 Agent 协作**：Kiana 只有宿主级 cron（配置文件驱动、`KIANA_CRON`/`cron.enabled` opt-in），没有 Claude Code 的 `/loop`、CronCreate/CronList/CronDelete、ScheduleWakeup 这类**模型可创建、会话内生效**的定时能力；子代理控制面本身已在 14 行 74 记为缺失，其上的**跨会话消息/会话列表**（SendMessage 寻址其他会话、ListAgents、crossSessionInbound）与 **Agent Teams**（队友邮箱、共享任务列表、展示模式）也没有任何小节提及；`--serve` 已能对外提供本地 SSE/WS/REST，但没有 Claude Code Remote Control 式的云端/移动端接管。
3. **一组 Claude Code 设置键**：companyAnnouncements、spinnerVerbs、spinnerTipsEnabled、verbose、viewMode、alwaysThinkingEnabled，以及权限边界三个键（blockReadsOutsideWorkingDirectories / blockWritesOutsideWorkingDirectories / denyInsteadOfPrompting）。Kiana 的 59 个类型化顶层键（17 行 66）里都没有；权限侧只有 workspace 模式内的 Ask/Deny 判定，没有独立开关。
4. **Codex 独有配置键**：file_opener、model_verbosity、hide_agent_reasoning、show_raw_agent_reasoning、review_model、disable_paste_burst。Kiana 的协议层已经读了 `textVerbosity`（默认写 `"low"`），但用户没有配置入口；IDE 侧有 lockfile 与 `${ideName}`，但没有打开器选择；review 侧连 `review` 设置命名空间都还没有（19 行 78）。
5. **三个命令/CLI 入口**：Codex 的 `/side`（打开临时侧聊、不打断主会话）与 `codex completion bash|zsh|fish|powershell`，Claude Code 的 `/security-review`（对分支未提交改动做安全专项审查）。Kiana 的 25 个内建命令（`crates/kiana-core/src/slash_commands.rs:114`）都没有；CLI 是纯 flag 解析，没有子命令与补全生成。

总体判断：这 23 项里没有一项会让 Kiana 失去编码 agent 的基本能力；9 项是「已有底层能力、缺用户入口/接线」（🟡），14 项是真正缺失（❌）。按投入产出，AskUserQuestion 是唯一建议升到 P1 的项（它直接决定 agent 能否结构化地向用户澄清需求，且 UI 已完成大半），其余维持 P2；Remote Control、Agent Teams、Workflow、`/side` 属于 L 级产品化项目，应后置到会话/多 Agent 主链路稳定之后。

## 与既有小节的分工

- **子代理控制面**（send_message/followup/wait/interrupt/resume_agent）：14 行 74 已列 ❌；本节只补其上的「跨会话寻址 + 会话列表 + 接收策略」，不重复控制面本身。
- **后台 / 云端会话与 agents 视图**：03 行 69 已列 ❌；本节只补 Remote Control（远程接管**本机**会话），不重复后台会话生命周期。
- **宿主级 cron**：23 行 69 已覆盖（CronJob/ScheduleSpec/CronScheduler；缺 daily/weekly/rrule 与投递路由）；本节只补「模型可创建、会话内生效」的定时任务。
- **managed-settings.d**：17 行 14 的现状与建议已明确「无 `.d` 目录、增加目录式」，不再单列。
- **hook 事件**（含 TeammateIdle / TaskCreated / TaskCompleted / SubagentStart / SubagentStop / ConfigChange / InstructionsLoaded / WorktreeCreate / WorktreeRemove）：13 已逐项覆盖；本节 Agent Teams 行不把 hook 缺失算作新缺口。
- **括号粘贴 / 大段粘贴折叠**：04 行 20/21 已覆盖；本节只补 Codex 的 burst 抑制键（不同机制）。
- **prompt 模板 `/name`、`/compact`、`/context`、`/review`、`/fork`、`/add-dir`、`/skills` 等**：各自小节已有行，不在本节重复。

## 功能清单

### 工具与模型交互（补充 07 工具系统 / 12 MCP / 14 子代理）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| AskUserQuestion 结构化提问工具 | 有：向用户提一组结构化问题（单选/多选/自由文本），默认一直等待；`askUserQuestionTimeout` 可设 60s/5m/10m 自动继续 | 无专用工具（细节参照细节待确认） | 🟡部分：TUI 对话框（Single/Multi/Text/YesNo）已实现，但只有测试调用，没有模型工具与生产入口 | `crates/kiana-interactive/src/render_core/modal.rs:122 AskUserQuestion`、`:208 AskUserDialog`、`:647 enqueue_ask_user`；调用方仅 `crates/kiana-interactive/tests/render_core_modal.rs:39,54,207,232,256,280,308,323,335`；`crates/kiana-tools/src/index.rs:136-152` 仅 8 个工具；`crates/kiana-ai/src/api/anthropic_messages.rs:133` 只是隐身工具名清单 | P1 | M | 新增 `ask_user` 工具（questions[]{id,header,question,options,multiSelect}），把请求挂到现有批准/待答队列，TUI 直接 enqueue 现有 AskUserDialog；答案作为工具结果返回；增加 `askUserQuestionTimeout` 设置并在超时后按「Other/跳过」语义继续 |
| 桌面/手机推送通知工具（PushNotification） | 有：本地会话发终端桌面通知；开通 Remote Control 或云会话时推送到手机 | 无 | 🟡部分：只有终端 OSC 9 与 `notifications.enabled`，模型无法主动通知 | `crates/kiana-tui/src/terminal.rs:336-339` OSC 9 序列；`crates/kiana-config/src/settings/schema.rs:735-736 NotificationsSettings.enabled`；`crates/kiana-tools/src/index.rs:136-152` 无通知工具 | P2 | S | 新增 `push_notification` 工具（title/body/priority），本地走 OSC 9（受 notifications.enabled 控制），Remote Control 接通后转发到手机；body 长度与频率做配额 |
| 向用户发送文件（SendUserFile） | 有：把文件/图片送到用户界面；Remote Control/云会话时到手机 | 无 | ❌缺失：没有任何工具把产物文件交给用户 | `crates/kiana-tools/src/index.rs:136-152`；grep `SendUserFile\|send_user_file` 在 crates/kiana-tools、kiana-core、kiana-session 均无命中 | P2 | S | 新增 `send_user_file` 工具（path/display），复用 plan_artifacts 的 artifact_store 做去重与校验；TUI 渲染附件卡与「打开」动作，远程时走上传 |
| 结束会话工具（EndConversation） | 有：模型调用即结束并锁定会话；headless `-p` 以退出码 1 结束 | 无 | ❌缺失：只有用户侧 `/quit`/信号退出 | grep `EndConversation\|end_conversation` 全仓无命中；`crates/kiana-tools/src/index.rs:136-152` 无对应项 | P2 | S | 新增 `end_conversation` 工具（reason），收到后停止本轮、写会话锁标记（新会话不可 resume 到锁定点），headless 退出码 1；需在权限层默认 Ask |
| 等待 MCP 服务器就绪工具（WaitForMcpServers） | 有：等待仍在连接的 MCP 服务器后继续；仅在工具搜索禁用时出现 | 无 | ❌缺失：启动等待存在但硬编码 10s，模型不能主动等待 | grep `WaitForMcpServers\|wait_for_mcp` 全仓无命中；`crates/kiana-builtin-extensions/src/mcp/index.rs:139-140 DEFAULT_STARTUP_WAIT_MS=10_000`、`:3622 wait_for_direct_servers`、`:4116 startup_wait_ms` | P2 | S | 新增工具：查询 MCP 连接状态，按超时参数等待 `wait_for_direct_servers` 完成并返回各 server 的 ready/failed；仅在 MCP 工具搜索关闭时注入工具池 |
| 动态 Workflow 工具（多子代理脚本编排） | 有：模型写 workflow 脚本编排大量子代理，后台执行，返回单一汇总结果 | 无（参照细节待确认） | ❌缺失：只有 agent 定义里的声明式 stage 顺序执行 | `crates/kiana-session/src/agent_definition/mod.rs:233`（「声明式 workflow stage. Phase 2 只支持按声明顺序执行」）；`crates/kiana-session/src/subagent/stages.rs:204`（`## Workflow stage`）；无脚本编排工具/入口 | P2 | L | 以 rquickjs 为沙箱提供 `workflow` 工具，脚本可 `agent(prompt, {model, name})`、`parallel`、`pipeline`；复用 Work/Run 信封与 BackgroundTaskManager 落盘/中断，结果统一汇总为一条工具结果 |

接入提醒：以上任何工具落地时都要同步 `ToolName`（当前仅 8 项，`crates/kiana-tools/src/index.rs:136-152`）、线格式名、权限默认值、`tool_policy` 分支与输出截断策略；不要只加类型或只加 UI。

### 会话、调度与多 Agent（补充 03 会话 / 14 子代理 / 15 规划 / 21 平台）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 会话内定时任务 `/loop` + CronCreate/CronList/CronDelete + ScheduleWakeup | 有：`/loop 5m /cmd` 周期执行；Cron* 工具在**当前会话**内增删列定时任务；ScheduleWakeup 让模型自定步（1 分钟–1 小时，`stop:true` 结束） | 无 | ❌缺失：只有宿主级 cron（配置文件驱动、进程启动时 opt-in），模型与命令都不能创建会话内任务 | `crates/kiana-coding-agent/src/cron/store.rs:155 CronJob`、`cron/schedule.rs:59 ScheduleSpec`、`cron/scheduler.rs:120 CronScheduler`；`app.rs:836-856` cron 启动（`KIANA_CRON` 或 settings `cron`）、`:2660 cron_startup_config`；`crates/kiana-core/src/slash_commands.rs:103-114` 25 项无 loop；ToolName 无 Cron*/ScheduleWakeup | P2 | M | `/loop [interval] <prompt\|/cmd>` 解析后创建 session 归属的 CronJob；CronCreate/List/Delete 工具复用 CronScheduler，但 job 带 session_id 且只在本会话可见；ScheduleWakeup 作为自定步变体（next_run_at = now + delay），Stop 时清理；与 23 行 69 的宿主 cron 共享账本 |
| 跨会话消息与会话列表（SendMessage 跨会话 + ListAgents + crossSessionInbound） | 有：v2.1.224+ SendMessage 可寻址用户的其他 Claude Code 会话；ListAgents 支撑 `/list-agents`；`crossSessionInbound` 控制接收（accept/hold/refuse） | 无 | ❌缺失：既无跨会话寻址，也无会话注册表/列表工具（14 行 74 只覆盖子代理控制面） | 14 行 74（子代理 send_message/wait/interrupt 缺失）；grep `ListAgents\|list_agents\|cross_session\|crossSession` 全仓无命中（`crates/kiana-ai/tests/faux_provider.rs:564` 仅为缓存测试名） | P2 | M | 先做 14 行 74 的控制面；在 `~/.kiana/sessions` 注册运行中会话（id/name/cwd/状态），SendMessage 支持跨会话投递到目标会话队列；ListAgents 输出同机会话；加 `crossSessionInbound: accept\|hold\|refuse` 设置，消息来源标记为「非用户」并禁止代替用户审批 |
| Agent Teams（队友、邮箱、共享任务列表、展示模式） | 有（实验，`CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1`）：Agent 工具带 name 即成 teammate；邮箱 `~/.claude/teams/{team}/inboxes/{agent}.json`；共享任务列表（pending/in_progress/completed + 依赖）；`teammateMode`/`--teammate-mode`（in-process/tmux/iterm2）；idle/plan/shutdown 协议消息 | 无 | ❌缺失：subagent 只有父子回报，队友之间不能直连，没有共享任务列表与面板（hook 事件缺口已在 13 覆盖，不计入本行） | `crates/kiana-session/src/subagent/`（stages/work/permissions/runtime，无 mailbox/team 目录）；grep `teammate\|mailbox\|teams/` 在 crates 无实现；`crates/kiana-session/src/subagent/transcript.rs SubagentLink` 只有 parent-child 关系 | P2 | L | 复用 subagent 运行时：每个 teammate 一个持久会话 + JSON inbox；共享任务列表依赖 15 行 26 的统一 PlanState/Task 工具（当前也缺失，需先落地）；TUI 增加 teammate 面板（选择/查看 transcript/x 停止）；先做 in-process 模式，split pane 后置 |
| Remote Control（云端/移动端接管本机会话） | 有：从 claude.ai / 手机接管本地会话；`remoteControlAtStartup` 启动即开启；会话内 `/remote-control` 与 `claude remote-control` | 无（Codex cloud 是云端执行，不是接管本地会话；参照细节待确认） | 🟡部分：`--serve` 已把会话事件暴露成 SSE/WS/REST，但仅本地监听，无配对、无中继、无移动端（03 行 69 只覆盖后台/云端会话） | `crates/kiana-coding-agent/src/cli/args.rs:239-245`（serve/serve_addr/serve_token）、`:658-664` 解析、`:796-799` help；`app.rs:897 if parsed.serve`、`:2755-2761 DaemonConfig/bind_daemon/EventFeed`；grep `remote_control\|teleport` 全仓无命中 | P2 | L | 在 daemon 上增加出站中继与一次性配对码（token 轮换），远程端只读事件 + 受控输入通道；加 `remoteControlAtStartup` 设置与 `/remote-control`；权限审批必须回到持有终端的用户，不允许远程端代替批准 |

### 配置与设置（补充 09 权限 / 17 配置）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 组织公告（companyAnnouncements） | 有：settings 任意文件作用域，配置字符串/字符串数组，启动时展示 | 无 | ❌缺失：启动 UI 没有公告机制；仓库里唯一「启动文案组件」是彩蛋 | `crates/kiana-config/src/settings/schema.rs`（17 行 66 的 59 键表无该键）；`crates/kiana-coding-agent/src/cli/startup_ui.rs:1-20`（启动 TUI 无公告路径）；`crates/kiana-interactive/src/interactive_mode/commands/misc.rs:491-498 handle_demented_delves`（彩蛋，非公告） | P2 | S | 增加 `companyAnnouncements: string[]`（managed 层优先、项目可追加），启动 UI 渲染带忽略/确认的公告卡；内容长度与条数上限 |
| spinner 动词与提示（spinnerVerbs / spinnerTipsEnabled） | 有：`spinnerVerbs` 追加/替换等待动词；`spinnerTipsEnabled` 控制 spinner 下方提示 | 无（`tui.*` 有动画开关，具体键参照细节待确认） | 🟡部分：loader 支持自定义 frames（程序内选项），但无用户设置；提示文案只有一条硬编码 | `crates/kiana-tui/src/components/loader.rs:87-91 LoaderIndicatorOptions.frames`、`:188 Loader.default_frames`；`crates/kiana-interactive/src/components/tasks_dialog.rs:1631`（唯一硬编码 Tip）；schema 无 spinner 键 | P2 | S | 增加 `ui.spinnerVerbs: {mode:"append\|replace", verbs:[]}` 与 `ui.spinnerTipsEnabled`；loader 已有 frames 入口，接设置即可；tip 从固定表随机抽取 |
| verbose / viewMode（完整工具输出、视图模式） | 有：`verbose` 显示完整工具输出与展开 diff；`viewMode` 优先于 verbose 决定视图 | 无同名键（`hide_agent_reasoning` 等是反向开关；参照细节待确认） | 🟡部分：`--verbose` 存在但语义是「强制启动期详细输出，覆盖 quietStartup」，不是完整工具输出；settings 无 verbose/viewMode | `crates/kiana-coding-agent/src/cli/args.rs:234-235 pub verbose`、`:662-664` 解析、`:797` help「Force verbose startup (overrides quietStartup setting)」；schema 59 键无 verbose/viewMode | P2 | S | 拆开两个概念：`verbose` 设置（工具结果不截断/展开 diff/显示完整参数）与 `viewMode`（对话/详情），并保留 `--verbose` 作为启动日志覆盖；与 08 的输出截断上限联动 |
| 强制思考（alwaysThinkingEnabled） | 有：强制所有请求开启 thinking，忽略请求级关闭；不覆盖模型本身是否支持 | Codex 近似 `model_reasoning_effort`（16/17 已覆盖） | ❌缺失：只有默认思考级别与按模型级别 | `crates/kiana-config/src/settings/schema.rs:844-845 defaultThinkingLevel/modelThinkingLevels`、`:854/918-928 hideThinkingBlock`；无 alwaysThinkingEnabled | P2 | S | 增加 `alwaysThinkingEnabled: bool`，在请求构建时强制非 off 的 thinking budget；模型不支持时降级并给一次可见 warning |
| 权限边界细粒度设置（blockReadsOutsideWorkingDirectories / blockWritesOutsideWorkingDirectories / denyInsteadOfPrompting） | 有：可分别硬阻断工作目录外读/写；`denyInsteadOfPrompting` 把所有 Ask 变 Deny | Codex 近似 sandbox_mode × approval_policy（09 已覆盖） | 🟡部分：workspace 模式已对「读/写在工作区外」分别 Ask，read-only 模式直接 Deny；但没有独立开关，只有 headless 时 Ask→Deny | `crates/kiana-permissions/src/policy.rs:657 workspace_roots`、`:1477-1510`（ReadOnly Deny / Workspace Ask 读越界）、`:1521-1540`（写越界 Ask）、`:1564`（execute 触达越界 Ask）、`:1161 add_workspace_root`；grep 三个键全仓无命中 | P2 | M | 增加三个 settings 键并映射到 base_decision：blockReads/blockWrites 命中工作区外时直接 Deny（不受会话批准覆盖），denyInsteadOfPrompting 把 Ask 分支统一转 Deny；保留现有 mode 作为默认值来源 |

### Codex 配置差异（补充 16 模型 / 17 配置 / 19 集成）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| `file_opener`（IDE 打开器选择） | 无同名键（IDE 扩展自动处理） | 有：`vscode`/`vscode-insiders`/`windsurf`/`cursor`/`none`，默认 `vscode` | ❌缺失：有 IDE lockfile 与 ideName，但没有「用哪个编辑器打开」的配置 | `crates/kiana-coding-agent/src/ide/lockfile.rs:13`（lockfile 示例含 `"ideName": "vscode"`）、`crates/kiana-coding-agent/src/ide/`（lockfile/protocol/startup）；19 行 78 明确无 `diffTool` 等 IDE 设置键；grep `file_opener\|fileOpener` 无命中 | P2 | S | 增加 `ide.fileOpener` 枚举（vscode/vscode-insiders/windsurf/cursor/none），供 openDiff 与「在编辑器中打开」使用；none 时退化为终端输出路径 |
| `model_verbosity`（响应详细度） | 无 | 有：`low`/`medium`/`high`，映射 Responses API 的 `text.verbosity` | 🟡部分：协议层已读 `textVerbosity`（缺省回退 `"low"`），用户无设置键 | `crates/kiana-ai/src/api/openai_codex_responses.rs:174-176 pub text_verbosity`（注释：缺省或空串回落 `"low"`）；schema 无该键 | P2 | S | 暴露 `models.<id>.textVerbosity` 或顶层 `modelVerbosity`，映射现有 `text_verbosity`；按 provider 能力校验，非 Responses provider 忽略 |
| `hide_agent_reasoning` / `show_raw_agent_reasoning` | 无直接对应（思考展示由 verbose/thinking 控制） | 有：分别隐藏推理摘要、显示原始推理 | 🟡部分：只有 `hideThinkingBlock` 一个开关，不能单独控制「原始推理」 | `crates/kiana-config/src/settings/schema.rs:854/928 hideThinkingBlock`；grep `hide_agent_reasoning\|show_raw_agent_reasoning` 无命中 | P2 | S | 增加 `ui.hideAgentReasoning` 与 `ui.showRawAgentReasoning`（后者默认 false）；与 thinking block 渲染合并成三态：隐藏摘要/显示摘要/显示原文 |
| `review_model`（评审模型） | 无同名键（/review 用当前模型；参照细节待确认） | 有：为 `/review` 指定独立模型 | ❌缺失：reviewer 子代理可用，但没有评审模型配置；19 行 78 明确没有 `review` 命名空间 | `crates/kiana-session/src/agent_definition/mod.rs:1272-1274`（内置 reviewer，只给 read/ls/grep/find）；grep `review_model\|reviewModel` 无命中 | P2 | S | 增加 `review.model`（provider/id），reviewer 定义解析时覆盖模型；`/review` 与 Work 的 review_findings stage 共用 |
| `disable_paste_burst` / `tui.disable_paste_burst` | 无（终端级括号粘贴，无 burst 启发式） | 有：关闭「突发键入被识别为粘贴」的处理 | 🟡部分：已支持括号粘贴与大段粘贴折叠，但没有 burst 检测，也没有对应开关 | `crates/kiana-tui/src/stdin.rs:120-129 BRACKETED_PASTE_START/END`、`:642`/`:662 paste_buffer`；`crates/kiana-tui/src/terminal.rs` 启用 bracketed paste；grep `paste_burst\|disable_paste_burst` 无命中 | P2 | S | 若要移植 burst 启发式，提供 `tui.pasteBurst: on\|off`（默认 on）与阈值；否则在文档中明确 Kiana 只依赖 bracketed paste，声明与 Codex 的行为差异 |

### 命令与 CLI（补充 06 斜杠命令 / 18 headless）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| `/side` 临时侧聊 | 无同名命令（`/fork` 把本地对话复制到新会话或 worktree，语义不同） | 有：打开一个临时侧聊，**不打断主会话**，可随时回到主线 | ❌缺失：25 个内建命令无 side | `crates/kiana-core/src/slash_commands.rs:103-114 BUILTIN_SLASH_COMMANDS`（25 项含 fork/clone，无 side）；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881 dispatch_submit` 无分支 | P2 | M | 新增 `/side [prompt]`：以当前会话为上下文开一个临时会话（复用 fork 的历史快照），在独立容器渲染并允许切换；主会话状态不变，退出侧聊即丢弃或提示保存 |
| shell 补全生成（`codex completion`） | 参照细节待确认（官方 CLI 参考未见同名子命令） | 有：`codex completion bash\|zsh\|fish\|powershell`，用 `eval "$(codex completion zsh)"` 加载 | ❌缺失：CLI 是纯 flag 解析，无子命令与补全生成 | `crates/kiana-coding-agent/src/cli/args.rs`（clap `Parser`，无子命令）；`crates/kiana-coding-agent/src/cli/` grep `completion` 无命中 | P2 | S | 增加 `kiana completion bash\|zsh\|fish\|powershell`，用 clap_complete 生成；同时补安装说明，避免手写脚本 |
| `/security-review` 安全专项审查 | 有：对当前分支未提交改动做安全审查（内置命令/技能） | 无同名斜杠命令；另有独立 Codex Security CLI（扫描本地仓库，见 docs/security/cli） | ❌缺失：有 `/review` 需求行（19 行 34）与 reviewer 子代理，但没有安全专项入口 | 19 行 34（`/review` / `/code-review` 仍缺用户命令）；`crates/kiana-session/src/agent_definition/mod.rs:1272` reviewer；grep `security-review\|security_review` 全仓无命中；`slash_commands.rs:114` 无该命令 | P2 | M | 以 bundled skill 形式提供 `/security-review`：复用 reviewer 只读子代理 + `/diff` 范围，提示词聚焦注入/鉴权/密钥/路径穿越等类别，输出 file:line+severity，可选 `--fix` 交给主代理修复 |

## 建议顺序

1. **先补 P1 的 AskUserQuestion**：UI 已完成 80%，只差工具定义、待答队列与超时设置；这是唯一直接影响日常交互质量的项。
2. **再做「已有底座 + 缺接线」的一批 S 项**：push_notification、send_user_file、end_conversation、wait_for_mcp、spinnerVerbs/spinnerTipsEnabled、verbose/viewMode、alwaysThinkingEnabled、file_opener、model_verbosity、review_model、completion、`/security-review`。它们大多 1 个 crate 内即可完成，不改变架构。
3. **权限三个键与跨会话消息**属于安全边界相关，建议与 09 的路径 glob / fail-closed 一起设计，避免出现「设置写了但不生效」的第二个静默回退点。
4. **会话内 cron、`/side`、Agent Teams、Workflow、Remote Control** 是产品化大项，依赖会话注册表、任务控制面与 daemon 中继，建议在 03/14 的主链路收敛后再排期；不要先做 UI 面板而没有消息/任务底座。

## 参照来源

- Claude Code：工具参考（AskUserQuestion/PushNotification/SendUserFile/EndConversation/WaitForMcpServers/Workflow/ListAgents/CronCreate/CronList/CronDelete/ScheduleWakeup）、settings 参考（companyAnnouncements/spinnerVerbs/spinnerTipsEnabled/verbose/viewMode/alwaysThinkingEnabled/askUserQuestionTimeout（60s/5m/10m）/blockReadsOutsideWorkingDirectories/blockWritesOutsideWorkingDirectories/denyInsteadOfPrompting）、Agent Teams、跨会话消息、Remote Control、斜杠命令与 `/security-review` 页面。
- Codex：config 参考（file_opener/model_verbosity/hide_agent_reasoning/show_raw_agent_reasoning/review_model/disable_paste_burst）、CLI 参考（completion）、斜杠命令参考（/side，28 项命令表）。
- 未逐项核对的页面已在表中标「参照细节待确认」；官方页面改版后键名可能变动，落地前需再核对一次。
