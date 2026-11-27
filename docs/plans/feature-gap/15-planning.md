# 计划模式与任务追踪

## 现状

Kiana 目前没有原生的“计划模式 + 任务追踪”产品链路：没有 `/plan`、`/todos`、`ExitPlanMode`、`TodoWrite` 或 `update_plan` 等用户入口，内建工具表仍只有 8 个 `ToolName`（`crates/kiana-tools/src/index.rs:136-216`），25 个内置斜杠命令中也没有计划或待办命令（`crates/kiana-core/src/slash_commands.rs:114-166`）。权限引擎有 `PermissionMode::ReadOnly`，并接受 `"plan"` 作为别名（`crates/kiana-permissions/src/mode.rs:37`），但 `as_str()` 只回 `"read-only"`（同文件 `:52`），CLI 帮助也只列 read-only/workspace/default/accept-edits/bypass（`crates/kiana-coding-agent/src/cli/args.rs:465-500,778`）；这说明“plan”只是权限模式别名，不是计划状态机。会话里有一个 `SessionPlanState { path, content, plan_mode, approved }`（`crates/kiana-session/src/agent_session/types.rs:639-667`），但它只由扩展的 `appendEntry("plan-mode", …)` 旁路写入，并在启动时从最后一个 `plan-mode` custom entry 恢复（`crates/kiana-session/src/agent_session/plan_artifacts.rs:121-130,262-299`，`core_init.rs:88`），既不驱动工具过滤、计划 UI，也不驱动审批。真正可用的只是周边积木：内置只读 `plan` 子代理（`crates/kiana-session/src/agent_definition/mod.rs:1336-1353`）、staged Work 的 `StageArtifact::Plan` 步骤 schema（`crates/kiana-session/src/subagent/stages.rs:108-123`）、压缩恢复的 `## Plan` 段（`crates/kiana-compaction/src/recovery.rs:370-400`）、plan 读取剪枝保护（`crates/kiana-compaction/src/pruning.rs:74,121-133`）、checkpoint 与 `/restore`（`crates/kiana-session/src/checkpoint/mod.rs:53-90`）、Work 验收证据门禁（`crates/kiana-session/src/acceptance.rs:229-400`，`crates/kiana-session/src/subagent/work.rs:120-138`）、审批 broker（`crates/kiana-session/src/approval_broker.rs:34,259`）与后台任务日志（`crates/kiana-session/src/background/mod.rs:1-60`）。这些积木彼此没有接通，计划状态、Work 计划、阶段计划还是三套互不相通的表示。唯一完整可运行的 `/plan` + `/todos` 实现是测试语料里的 `plan-mode` 扩展 fixture（`crates/kiana-extensions/tests/fixtures/corpus/extensions/plan-mode/index.ts:53,108,117,141,146`），它不在产品中、不会自动安装，且其 `TodoItem{step,text,completed}` 只有两态。

## 功能清单

> 参照口径：Claude Code 依据官方文档 `code.claude.com/docs/en/permission-modes`、`tools-reference`、`agent-sdk/todo-tracking`、`checkpointing`；Codex 依据官方 cookbook 的 `update_plan` 工具说明与官方中文镜像的 CLI slash commands 页。官方未写明的细节标“参照细节待确认”，不据此下结论。证据路径以仓库根 `/home/ctyun/code/kiana/` 为前缀，表中用相对路径。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 计划模式入口（快捷键、命令、启动参数） | `Shift+Tab` 在 auto→default→acceptEdits→plan 间循环；`/plan` 给单条 prompt 加计划前缀；`claude --permission-mode plan`；settings `defaultMode:"plan"`；状态栏显示 plan mode | `/plan` 切换当前会话到计划模式，可带内联 prompt；任务运行中不可用；进入后的限制与审批细节参照细节待确认 | 🟡 部分 | `crates/kiana-permissions/src/mode.rs:10,37,52`（`plan` 解析为 ReadOnly，`as_str` 只回 read-only）；`crates/kiana-core/src/slash_commands.rs:114-166`（无 `/plan`）；`crates/kiana-coding-agent/src/cli/args.rs:465-500,778`（解析接受 plan，帮助与错误文案不列）；`crates/kiana-interactive/src/components/approval_mode_indicator.rs:1-40`（只有模式显示，无 Shift+Tab 循环） | P0 | M | 把“计划态”做成 session 级状态，独立于 `PermissionMode`；新增 `/plan [prompt]`、`--plan`、settings `planning.planMode`；TUI 明确 Shift+Tab 在权限模式与计划态之间的语义；`plan` 权限别名保留但标 deprecated |
| 计划期只读约束（禁止改源码） | 计划态只读代码、可用 shell 探索，批准前编辑被阻断；shell 分三档：交互式 bypass、auto-mode 分类器、内置只读命令集加逐条批准 | 官方只说明切换到计划模式，限制细节参照细节待确认 | 🟡 部分 | `crates/kiana-permissions/src/policy.rs:1474-1494`（ReadOnly 仅允许工作区内 `ActionKind::Read`，其余 Deny）；`crates/kiana-permissions/src/request.rs:383-401`（bash/powershell 一律 `ActionKind::Execute`，不解析命令文本）；`crates/kiana-session/src/agent_session/types.rs:639-650`（`plan_mode` 只是布尔字段，无工具过滤） | P0 | M | 在工具策略/请求构造层加第二道 `plan_gate`：计划态且未批准时拒绝 write/edit/apply_patch，bash 只放只读白名单；不要只靠权限模式（allow 规则可覆盖，且它不知道计划态）；plansDirectory 作为唯一写例外 |
| Plan 子代理（研究/规划 agent） | Agent tool 可派 Explore/Plan/自定义子代理，独立上下文；子代理工具受 frontmatter 限制 | 官方文档未单列 planning 子代理，参照细节待确认 | ✅ 完整 | `crates/kiana-session/src/agent_definition/mod.rs:1336-1353`（内置 `plan`：只读、tools read/ls/grep/find、omit_claude_md）；`crates/kiana-session/src/subagent/task_tool.rs:7,118-151,181`（`subagent_type=plan`、`acceptance_criteria` 必填、`default_active=false`，需 `--tools +task`/`defaultTools` 开启） | P1 | S | 保持只读与验收要求；计划态默认暴露 task 或允许计划工具直接委派；让 plan 子代理输出结构化 steps（复用 `StageArtifact::Plan` schema），而不是纯文本 |
| 计划生成与结构化（计划文本/步骤数组） | 计划以文本/计划文件呈现，审批菜单确认；官方未公开统一步骤 schema，参照细节待确认 | `update_plan` 用 `plan:[{step,status}]` 表达步骤（官方 cookbook）；计划模式自身产出的计划结构未说明，参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/agent_session/types.rs:639-667`（`SessionPlanState` 只有 path/content/plan_mode/approved）；`crates/kiana-session/src/subagent/stages.rs:108-123,171-190`（`StageArtifact::Plan` 要求非空 `steps` 字符串数组，Strict 契约、最多重试 2）；`crates/kiana-session/src/subagent/work.rs:69,155`（`WorkPlanId` 只有字段） | P0 | L | 定义统一 `PlanState { id, revision, title, steps:[{id,text,status,acceptance,evidence}], path, mode }`；`content` 降级为渲染缓存；staged Work 的 Plan artifact 映射到同一结构；状态取 pending/in_progress/completed/blocked，并做 revision 单调校验 |
| 计划展示 UI（计划面板/状态栏） | 审批菜单展示计划全文，状态栏显示 plan mode，Ctrl+G 打开编辑器，task list 独立面板 | TUI 是否渲染计划/步骤列表未在官方文档说明，参照细节待确认 | ❌ 缺失 | `crates/kiana-interactive/src/components/approval_mode_indicator.rs:1-40`；`crates/kiana-session/src/panel_commands.rs:81-109`（PANEL_COMMANDS 只有 permissions/tasks/work/restore）；`crates/kiana-core/src/slash_commands.rs:114-166`（无 `/todos`）；无 plan/todo 组件 | P1 | M | 新增 `plan_panel`（当前 in_progress 高亮、n/m 计数、步骤证据），footer 增加 plan 进度；`/todos` 打开面板，`/plan` 打开计划详情；复用扩展 `setWidget/setStatus` 的数据模型，避免两套 UI |
| 计划审批流程（选项与权限切换） | 计划完成弹菜单：`Yes, and use auto mode`（无 auto mode 时 `Yes, auto-accept edits`；起始 bypass 时切 bypass）、`Yes, manually approve edits`、`No, keep planning`；批准后退出计划态并切对应权限模式；`showClearContextOnPlanAccept` 可加“批准并清空计划上下文” | 审批菜单与拒绝流程官方未说明，参照细节待确认 | ❌ 缺失 | `crates/kiana-session/src/agent_session/plan_artifacts.rs:282-287`（`approved` 只能由扩展 custom entry 写入）；`crates/kiana-session/src/approval_broker.rs:1-60,34`（broker 只处理工具/Work 审批事实）；`crates/kiana-session/src/panel_commands.rs:81-109`（无计划审批命令） | P0 | L | 复用 broker 的 append-only fact、首答胜出、argsDigest、TTL 模式，新增 `kiana.plan.approval.*`；请求绑定 `planRevision+stepsDigest`；选项映射到权限模式（manual→Default/AcceptEdits、auto→AcceptEdits、bypass→Bypass）；拒绝时把反馈写回下一 revision 并保持计划态；批准事件写入 session entry 供恢复 |
| 退出计划模式（ExitPlanMode） | `ExitPlanMode` 工具，tools-reference 定义为“Presents a plan for approval and exits plan mode”；权限规则只认裸名 | 未发现同名工具，参照细节待确认 | ❌ 缺失 | `crates/kiana-tools/src/index.rs:136-216`（8 个 ToolName，无 plan）；`crates/kiana-ai/src/api/anthropic_messages.rs:134-141`（ExitPlanMode/EnterPlanMode/TodoWrite 只出现在 OAuth 线名归一化列表） | P1 | S | 作为会话注入工具（与 task/yield/skill 同层），不要扩 8-tool `ToolName` 线协议；handler 调计划审批；Anthropic OAuth 保持原名；未配置计划 UI 的宿主返回“不支持”错误而不是静默退出 |
| 计划文件持久化（plansDirectory） | 计划文件在 `~/.claude/plans/` 或 `plansDirectory`；本会话 plan 文件是受保护路径例外 | 计划文件位置未说明，参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/agent_session/plan_artifacts.rs:291-297,302-315`（读 `planFilePath/planPath/plan_path/path`，`local://` 或相对 cwd）；`types.rs:639-650`（path 随 custom entry 持久化）；产品无写入方、无目录配置 | P1 | M | settings `planning.plansDirectory`（默认 `<agent_dir>/plans`，项目可设 `.kiana/plans`）；原子写 `<planId>.md`，带 revision frontmatter；路径写入 PlanState；将 plansDirectory 加入计划态唯一可写区和只读保护例外；写失败降级为 entry-only 并在 UI 提示 |
| 计划文件编辑（Ctrl+G/编辑器） | `Ctrl+G` 在审批前用默认编辑器打开并编辑计划 | 参照细节待确认 | ❌ 缺失 | `crates/kiana-ext-api/src/ui.rs:734`（`editor` 原语存在）；`crates/kiana-extensions/tests/fixtures/corpus/extensions/plan-mode/index.ts`（fixture 的 Refine 用 `ctx.ui.editor`）；产品无按键/命令 | P2 | S | TUI 计划面板绑定 Ctrl+G → 复用 `ui.editor` 实现；`/plan edit` 同路径；用户保存视为新 revision，必须重新审批；编辑器退出码/空内容不覆盖原计划 |
| 跨会话恢复计划 | 会话恢复保留计划文件与计划上下文；恢复优先级官方未细述，参照细节待确认 | `update_plan` 跨压缩/恢复的 durable 说法来自第三方，官方待确认 | 🟡 部分 | `crates/kiana-session/src/agent_session/core_init.rs:88`（启动时 `plan_state_from_entries`）；`plan_artifacts.rs:262-272`（最后一个 `plan-mode` custom entry 生效）；`agent_session/mod.rs` appendEntry 处理器先 `observe_plan_custom_entry` 再持久化 | P1 | S | 原生状态写 `kiana.plan.state` custom entry（含 schemaVersion/revision），启动与切分支取最后有效 revision；同时校验 plan 文件 hash；`plan-mode` 仅作导入兼容；恢复失败回退空计划并记诊断，不阻塞会话 |
| 计划注入上下文（每轮/压缩后） | 计划态的计划内容进入模型上下文；官方对注入机制未细述，参照细节待确认 | 计划态上下文注入细节参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/agent_session/request.rs:123-130,328,352,460`（`pending_recovery_attachment` 一次性附加）；`crates/kiana-session/src/agent_session/compaction.rs:575-579`（Work 范围压缩清空 plan.content）；`crates/kiana-session/src/work_context.rs:810-922`（只有 Work context 注入） | P1 | M | 计划态每轮注入 `<plan-context source="user_data">`（revision、active/pending 步骤、计划文件路径、约束、审批状态）；completed 步骤折叠为计数；与 Work context 合并去重；保持字节稳定以便 prompt cache；超预算优先丢 completed 细节 |
| 计划读取保护（剪枝） | 本会话 plan 文件是受保护路径例外；剪枝机制官方未说明，参照细节待确认 | 参照细节待确认 | ✅ 完整 | `crates/kiana-compaction/src/pruning.rs:74,121-133,402`（`ProtectedToolMatcher::PlanRead{paths}`、`with_plan_paths`、按路径/前缀匹配）；`crates/kiana-session/src/agent_session/plan_artifacts.rs:110-113`（`plan_prune_config` 接线）；`types.rs:662`（`prune_paths`） | P2 | S | 统一 PlanState 后把 plan 文件、plan 工具结果、`/todos` 快照都纳入保护；revision 更新时替换旧路径；补“保护生效”的测试快照 |
| 压缩时保留计划（`## Plan` 段） | 计划保存在计划文件，压缩后仍可在后续轮次引用；具体恢复段官方未细述，参照细节待确认 | `update_plan` 跨压缩持久为第三方说法，官方待确认 | ✅ 完整 | `crates/kiana-compaction/src/recovery.rs:370-400`（渲染 `## Plan`、Plan mode、Approved、Plan file、content/不可用警告）；`crates/kiana-session/src/agent_session/compaction.rs:575-579` 与 `run.rs:782-786` 附加；`request.rs:123-130` 消费 | P2 | S | 结构化后恢复段渲染步骤状态与 active step，而不只是 content；Work 范围压缩保留“计划路径+objective”即可；补 insta 快照防止格式漂移 |
| Todo 工具与三态状态机 | `TaskCreate/TaskGet/TaskUpdate/TaskList`；状态 pending/in_progress/completed，TaskUpdate 还可用 deleted 删除；支持 dependencies/details/activeForm；`TodoWrite` 为旧版，默认被 Task 工具替代；可用 `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`、`--tools`、`--allowedTools` 开启（按模型默认） | `update_plan`（默认 TODO 工具）：可选 `explanation` 加必填 `plan:[{step,status}]`，status 为 pending/in_progress/completed，最多一个 in_progress（官方 cookbook） | ❌ 缺失 | `crates/kiana-tools/src/index.rs:136-216`（8 个内建工具无 todo/plan）；`crates/kiana-tools/src/` 无 todo/plan 模块；fixture `.../plan-mode/index.ts` 的 `TodoItem{step,text,completed:boolean}` 只有两态且只在测试语料 | P0 | M | 新增会话注入 `update_plan`（Codex 兼容 schema），内部写统一 PlanState；另提供 `TodoWrite`/Task 兼容别名映射同一状态（不要两套存储）；校验非空步骤、最多一个 in_progress、revision 单调；工具默认 active（不要像 task 默认关闭）；结果返回紧凑 diff 计数而非整表 |
| Todo 展示 UI（列表/`/todos`/状态栏） | 交互式 task list 面板随 Task 工具实时更新，显示状态与完成计数；TUI 组件名/命令参照细节待确认 | TUI 计划/步骤展示细节参照细节待确认 | ❌ 缺失 | `crates/kiana-session/src/panel_commands.rs:81-109`（只有 permissions/tasks/work/restore）；无 todo 组件；fixture 用 `ctx.ui.setStatus("plan-mode", …)` 和 `setWidget` 渲染清单，但仅测试语料 | P0 | M | 原生 todo widget（n/m、当前步骤、blocked 提示），`/todos` 打开全量列表，完成后自动折叠；与 plan panel 共用一个渲染器；扩展 setWidget 仍可覆盖/追加，但产品状态源唯一 |
| Codex `update_plan` 兼容 | 使用 Task 工具，不兼容 `update_plan` 名称 | 原生 `update_plan`（见左） | ❌ 缺失 | 全仓库无 `"update_plan"` 工具定义；`crates/kiana-ai/src/api/anthropic_messages.rs:134-141` 只有线名归一化；`crates/kiana-tools/src/index.rs` 无此工具 | P2 | S | 直接采用 Codex 的 `update_plan` 名称与参数作为主接口（模型提示词与生态可复用），`TodoWrite`/TaskUpdate 作为可选别名；在 provider 适配层做名称映射，不复制业务逻辑；文档明确 Kiana 的 PlanState 是唯一事实源 |
| 模型侧计划纪律（提示词约束） | 计划态系统提示要求先研究再计划，task 工具带提醒；复杂任务（3+ 步）建清单；完整提示词未公开，参照细节待确认 | 系统提示明确规定步骤 1 句、5-7 词、最多一个 in_progress、完成即推进、全部完成后再次 update_plan 收尾（官方 cookbook/系统提示转载） | ❌ 缺失 | 无 plan/todo 系统提示段；内置 plan 子代理 prompt 仅 “Inspect the codebase and produce a concrete implementation plan. Do not modify files.”（`crates/kiana-session/src/agent_definition/mod.rs:1342`）；无每轮 reminder | P1 | S | 系统提示增加计划纪律段（何时建计划、步骤粒度、状态推进、禁止假完成、计划外发现先改计划）；每轮按计划态追加低 token reminder；tool description 与提示词由同一模板生成，避免漂移 |
| 长任务分解（多步规划） | 计划态先研究再给计划；todo 面向 3+ 步任务；子代理并行研究 | `/plan` 面向 multi-step planning；goal 加 update_plan 长任务为第三方说法，参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/agent_session/work_stages.rs:19-176`（顺序 stage、每 stage 预算/产物、review gate）；`crates/kiana-session/src/agent_definition/mod.rs:235-298,897-900`（`AgentStage`、stages 要求 `isolation: shared`）；普通会话无分解 | P1 | M | 把 staged Work 的 Plan artifact 暴露为通用计划生成器；普通会话先 `update_plan` 再执行；可选“按步骤生成 Work stages”一键转换；长任务默认提示建计划而不是自动无限拆 |
| 进度追踪（步骤级状态） | TaskUpdate 实时改状态，task list 显示完成计数 | update_plan 逐步推进；TUI 进度展示待确认 | 🟡 部分 | Work/Run 进度存在：`crates/kiana-session/src/work_context.rs:810-922`（append_run_state 注入 acceptanceStatus/leaves/evidenceCount）；`crates/kiana-session/src/panel_commands.rs:490`（`format_work_header` 显示 state/uid/runs/tip）；`types.rs:639-650` 无步骤状态 | P1 | M | 统一 PlanState 作为唯一进度源；每次 `update_plan` 追加 revision entry 并触发事件；UI 增量渲染；把 in_progress 与当前 tool call/Work run 关联；完成/取消时冻结 revision |
| 后台任务与 `/tasks` | 后台任务/后台 agent，`TaskStop` 停止，`TaskOutput` 已移除（v2.1.277），任务列表可查看；细节参照细节待确认 | 后台任务细节参照细节待确认 | ✅ 完整 | `crates/kiana-session/src/background/mod.rs:1-60`（生命周期、durable journal、sweep、`KIANA_BACKGROUND_CONCURRENCY`）；`crates/kiana-session/src/panel_commands.rs:81-109`（`/tasks`）；未启用时报 “Background tasks are not enabled for this session.” | P2 | S | 保持现状；`/tasks` 关联 plan 步骤（该任务属于哪个 in_progress step）；计划态提示“长命令可后台继续”，避免阻塞步骤 |
| 完成门禁（未完成步骤阻止结束） | todo 生命周期期待全部完成，但官方未声明硬门禁，参照细节待确认 | 系统提示要求完成时把全部步骤标 completed；是否有硬门禁官方未说明，参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/subagent/work.rs:120-138`（`WorkAcceptancePolicy::RequirePassed` 把 Failed/Unverified 视为失败）；`agent_session/mod.rs` 的 `verify_work`/`force_accept_work`（约 2430-2765，force accept 写 `UserAcceptedUnverified`）；无 plan 步骤门禁 | P1 | M | turn 结束前检查计划：存在 pending/in_progress 时插入一次宿主提醒并允许继续；模型尝试最终回答时阻止一次并提示 `update_plan`；UI 需用户显式“仍有步骤未完成，结束”才放行；保留用户取消/超时逃生口，避免死锁；Work 的 RequirePassed 只用于 Work，不默认套到普通会话 |
| 自检与证据（步骤到验收） | 通过 Bash 跑测试、hooks 校验；计划步骤与证据绑定官方未述，参照细节待确认 | 未述，参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/acceptance.rs:70-72,277-314`（`file:`/`file_written:`/`tests_passed:` 家族）；`:229-251`（无匹配执行时 Unverified，绝不静默成功）；`crates/kiana-session/src/subagent/verify.rs`（证据哈希校验）；`/work verify`/`accept` 入口 | P1 | M | `PlanStep` 增加可选 `acceptance`，完成时用现有 acceptance 引擎验证；step→evidence 写入 plan revision；无证据只能标 completed_without_evidence 并在 UI 警示；`/work verify` 复用同一结果，避免两套验收 |
| 计划中途调整（重规划/编辑） | 审批菜单 `No, keep planning` 反馈；Ctrl+G 直接改计划；可再次 `/plan` | update_plan 可随时重写 plan 数组；`/plan` 可带内联 prompt（官方中文镜像） | ❌ 缺失 | 无计划编辑命令/工具；`SessionPlanState` 只从扩展 entry 读；用户只能发聊天消息；`/work fork` 存在但与计划无关 | P1 | S | `update_plan` 支持 revision 重写（不做增量 diff 合并）；`/plan edit`/Ctrl+G 打开计划文件；拒绝审批时把反馈写入下一 revision 并保持计划态；旧 revision 保留可审计；重写超过阈值时提示确认 |
| 多步检查点与回滚 | 每个开始 turn 的 prompt 前自动 checkpoint；`/rewind` 或 `/undo`、Esc Esc 打开菜单，支持恢复代码/对话/摘要；每会话保留最近 100 个；仅 Bash 修改不跟踪 | 参照细节待确认 | ✅ 完整 | `crates/kiana-session/src/checkpoint/mod.rs:53-90`（`MUTATING_TOOL_NAMES`、`ensure_checkpoint_before_tool`）；`checkpoint/ledger.rs:4-6,165`（agent 写入 sha256，用户改过的文件跳过并记 `skipped_user_edits`）；`/restore` 预览加确认 | P2 | S | checkpoint 事件带上 plan revision/step id；`/restore` 同时回滚 plan 状态（当前只回滚文件，计划会残留）；恢复后把计划标为需重新审批；保持用户修改保护语义 |
| Work 与计划对应（plan→Work） | 无 Work 抽象；计划审批后直接进实现会话 | 无 Work 抽象；plan 加 goal | 🟡 部分 | `crates/kiana-session/src/subagent/work.rs:55-155`（WorkHeader objective/constraints/acceptance，`WorkPlanId` 字段）；`work_graph.rs:40-120`（节点只读 `plan_id`）；`crates/kiana-session/src/agent_definition/mod.rs:180-232`（`StageArtifact::Plan`）；`/work` 无计划步骤 | P2 | L | 做 `plan → Work` 转换：步骤成为 stages，step acceptance 成为 Work acceptance；WorkHeader 增 `planId/planRevision`；`/work create --from-plan`；Work 进度反写 plan 步骤状态；这是 Kiana 的差异化能力，排在 P0/P1 之后 |
| 计划审批与阻塞（broker） | 计划审批菜单阻塞执行；批准后切权限模式；`showClearContextOnPlanAccept` | 参照细节待确认 | 🟡 部分 | `crates/kiana-session/src/approval_broker.rs:1-60,34,259`（append-only `kiana.approval.*`、首答胜出、argsDigest、10 分钟 TTL、派生 awaiting_approval）；只用于工具调用/Work，无 plan 审批 | P1 | M | broker 增加 `ApprovalKind::Plan` 或独立 `kiana.plan.approval.*` 事实族；绑定 approvalId、planRevision、stepsDigest；TTL 可配；超时视为拒绝并保持计划态；审批审计可回放；不要与 tool approval 共用 id 空间 |
| 只读 bash 白名单 | 计划态内置只读命令集；无 auto mode 或关闭 useAutoModeDuringPlan 时白名单外命令逐条批准；有 auto mode 时分类器审查；交互式 bypass 可无提示 | 参照细节待确认 | ❌ 缺失 | `crates/kiana-permissions/src/policy.rs:1474-1494`（ReadOnly 下 Execute 全 Deny）；`crates/kiana-permissions/src/request.rs:383-401`（bash 一律 Execute，不解析命令）；fixture 的 `isSafeCommand` 只在扩展内 | P1 | M | 在权限层或 bash 前置检查加命令分类器（只读/变更/未知）；计划态只读白名单（git status/diff/log、ls/find/grep/rg、cat/head/tail、sed -n、wc、pwd 等）；含重定向/管道/命令替换的复合命令逐段判定，任一变更段即拒绝；白名单可通过 `planning.readOnlyShell.allow/deny` 配置；未知命令请求批准而不是直接执行 |

## 用户现在怎么配置

当前与计划/任务追踪相关的配置入口全部是“间接入口”，没有一处以 plan 命名：

| 入口 | 位置与格式 | 现有字段/取值 | 证据 |
|---|---|---|---|
| 权限模式 CLI | `kiana --permission-mode <mode>`，也支持 `--permission-mode=<mode>` | read-only/workspace/default/accept-edits/bypass；`plan` 能被解析为 ReadOnly，但帮助与错误文案不列；`--yes` 走 bypass | `crates/kiana-coding-agent/src/cli/args.rs:465-500,778`；`crates/kiana-permissions/src/mode.rs:37` |
| 权限设置（全局/项目/本地/托管） | 全局 `<agent_dir>/settings.json`（默认 `~/.kiana/agent/settings.json`，可用 `KIANA_CODING_AGENT_DIR` 改）；项目 `<cwd>/.kiana/settings.json`；本地 `<cwd>/.kiana/settings.local.json`；托管 `/etc/kiana/managed-settings.json` | `permissions.mode` 与 `permissions.defaultMode`（mode 优先）、`permissions.rules`、`permissions.allow/deny/ask`、`addDirs/workspaceRoots/additionalDirectories`、`disableBypassPermissionsMode` | `crates/kiana-config/src/settings/mod.rs:168-172,1197-1215`；`crates/kiana-core/src/config.rs:1638-1667`；`crates/kiana-permissions/src/policy.rs:880-960`；`crates/kiana-config/src/settings/strict.rs:230-290` |
| `/permissions` 对话框 | TUI 内 `/permissions`，`m` 切换模式并持久化到 Session/Project/Local/User | 模式与规则；不涉及计划态 | `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:490-530` |
| CLI 权限规则 | `--allow <rule>`、`--deny <rule>`、`--add-dir <dir>` | 规则语法与 settings 相同；可用来给计划期 bash 临时放行（但无法表达“仅计划态”） | `crates/kiana-coding-agent/src/cli/args.rs:500-545` |
| Continuity 总开关/分项 | settings `continuity: true` 或对象 `{enabled,dir,execution,checkpoints,background,work,acceptance}`；env `KIANA_CONTINUITY`、`KIANA_CONTINUITY_EXECUTION`、`KIANA_CONTINUITY_CHECKPOINTS`、`KIANA_CONTINUITY_BACKGROUND`、`KIANA_CONTINUITY_WORK`、`KIANA_CONTINUITY_ACCEPTANCE`、`KIANA_CONTINUITY_DIR` | 控制 Work/验收/checkpoint/后台/执行声明；总开关只给默认值，分项显式真值可单独开启；env 只做 kill-switch | `crates/kiana-session/src/continuity.rs:1-161`；`crates/kiana-session/src/agent_session/core_init.rs:43-53,87-88` |
| 后台任务并发 | env `KIANA_BACKGROUND_CONCURRENCY` | 进程级后台任务并发上限 | `crates/kiana-session/src/background/mod.rs:60-80` |
| 工具激活 | CLI `--tools/-t`（如 `+task`）；settings `defaultTools`；agent frontmatter `tools`/`disallowedTools` | `task` 工具默认 `default_active=false`，不显式开启时子代理不可见；内建 8 工具默认可见 | `crates/kiana-session/src/subagent/task_tool.rs:7,181`；`crates/kiana-config/src/settings/mod.rs:168-172,1180-1215`；`crates/kiana-session/src/agent_session/builtin_tools.rs:145-174` |
| Agent 定义（含 `plan` 子代理） | Markdown frontmatter，来源优先级 builtin<plugin<user<project<policy<flag；用户 `<agent_dir>/agents`、项目 `<cwd>/.kiana/agents`、策略 `/etc/kiana/agents`、`--agents <json>`、settings `agents` | `tools`/`disallowedTools`/`permissionMode`/`model`/`maxTurns`/`isolation`/`stages`；内置 `plan` 是只读子代理；`stages` 要求 `isolation: shared` | `crates/kiana-session/src/agent_definition/mod.rs:53-59,474-483,897-900,1336-1353` |
| plan-mode 扩展（仅测试语料） | 需手动以 `--extension/-e` 安装 `crates/kiana-extensions/tests/fixtures/corpus/extensions/plan-mode` | 注册 `--plan` flag、`/plan`、`/todos`、Ctrl+Alt+P；`setActiveTools` 切工具；`appendEntry("plan-mode", {enabled,todos,executing,toolsBeforePlanMode})`；`setStatus`/`setWidget` 渲染 todo | `crates/kiana-extensions/tests/fixtures/corpus/extensions/plan-mode/index.ts:53,63,108,117,141,146`；同目录 `README.md` |
| 内置命令/面板 | `/permissions`、`/work`、`/tasks`、`/restore`；无 `/plan`、`/todos` | `/work` 支持 list/create/use/status/runs/submit/verify/accept/reject/close/fork/approvals/approve/deny；`/tasks` 列后台任务；`/restore` 预览后确认 | `crates/kiana-session/src/panel_commands.rs:81-109,490-575`；`crates/kiana-core/src/slash_commands.rs:114-166` |

当前问题：

- **分散**：计划相关状态横跨 `permissions`（模式）、`continuity`（Work/验收）、`defaultTools`（task 可见性）、agent frontmatter（stages）和扩展安装（plan-mode fixture），没有一个 `planning` 配置对象。用户想“开启计划模式”时不知道该改哪一层。
- **命名不一致**：`PermissionMode` 的 `plan` 是 `read-only` 的别名，`as_str()` 永远回 `read-only`；settings 同时接受 `permissions.mode` 与 `permissions.defaultMode`；可写目录同时叫 `addDirs`、`workspaceRoots`、`additionalDirectories`；`layers.rs` 注释写用户设置是 `~/.kiana/settings.json`，实际 `get_agent_dir()` 拼的是 `~/.kiana/agent/settings.json`（`crates/kiana-config/src/settings/layers.rs` 对 `crates/kiana-core/src/config.rs:1638-1667`）。
- **缺校验/缺 schema**：`plan-mode` custom entry 的 key 靠约定（`enabled/approved/content/planFilePath/planPath/plan_path/path`），未知 key 静默忽略（`plan_artifacts.rs:278-299`）；没有计划步骤 schema、revision 校验、plansDirectory 校验，也没有计划审批的 TTL/选项配置。`update_plan` 一类工具根本不存在，因此没有可校验的输入 schema。
- **无文档且入口不可发现**：`--permission-mode plan` 实际可解析但帮助/错误文案不列（`args.rs:465-500,778`）；帮助里关于 `--plan` 的唯一线索是“Extensions can register additional flags (e.g., --plan from plan-mode extension)”这句示例（`args.rs:809`），产品没有该扩展。`plan-mode` fixture 只在测试语料里，正常安装不会带上。
- **开启语义割裂**：即使装好 fixture，产品只读 `enabled/approved/content/path` 四类 key，todo 列表（`todos`）不会被产品恢复或展示；fixture 自己从 custom entry 里读 todo，但一旦扩展被禁用，计划态就只剩一个布尔值。连续性的 Work/验收/后台各有“not enabled”错误文案（如 `/work` 的 “Work ledger is not enabled for this session.”，`panel_commands.rs:197`），用户需要知道设置/环境变量两套开关。
- **只读 bash 无配置**：ReadOnly 模式把所有 bash 判为 `Execute` 并拒绝（`policy.rs:1474-1494`、`request.rs:383-401`），用户无法通过 settings 给计划态配“只读命令白名单”；只能写宽泛的 allow 规则，既不安全也无法限定计划态。

## 建议的配置形态

原则：沿用 Kiana 现有的分层 `settings.json`（Builtin<System<Managed<Enterprise<User<Project<Local<CliFlag<Session>），新增一个与 `continuity` 同风格的顶层 `planning` 对象；不发明新的配置文件格式。计划状态写 session entry，计划正文写 Markdown 文件，所有 JSON/session 字节仍走 `kiana-json`（`ARCHITECTURE.md` §4.3 的硬约束）。

### 1. 项目 settings：完整的计划配置

`.kiana/settings.json`：

```json
{
  "planning": {
    "planMode": "approval",
    "tracking": "update_plan",
    "plansDirectory": ".kiana/plans",
    "maxInProgress": 1,
    "requireReconcile": true,
    "context": {
      "inject": "auto",
      "maxSteps": 20,
      "includeCompleted": false
    },
    "approval": {
      "ttlSeconds": 600,
      "clearContextOnAccept": false,
      "defaultChoice": "keep_planning"
    },
    "readOnlyShell": {
      "enabled": true,
      "allow": [
        "git status*",
        "git diff*",
        "git log*",
        "rg *",
        "grep *",
        "ls *",
        "find *",
        "sed -n *"
      ],
      "deny": ["git commit*", "git push*", "rm *", "mv *"]
    }
  }
}
```

字段语义：

| 字段 | 取值 | 默认 | 说明 |
|---|---|---|---|
| `planMode` | `off` / `advisory` / `approval` / `strict` | `approval` | off 不暴露计划模式；advisory 可计划但不阻塞编辑；approval 需计划审批后才编辑；strict 还要求每步验收证据 |
| `tracking` | `update_plan` / `todo_write` / `task_tools` / `off` | `update_plan` | 选择模型侧工具名；三者映射同一 PlanState，不是三套存储 |
| `plansDirectory` | 路径 | `<agent_dir>/plans` | 计划文件目录；项目可设 `.kiana/plans`；该目录是计划态唯一可写区，并加入 permission/checkpoint 保护例外 |
| `maxInProgress` | 正整数 | `1` | 同一时刻允许的 in_progress 步骤数；默认与 Codex 一致 |
| `requireReconcile` | bool | `true` | 结束前若仍有 pending/in_progress，先要求一次 update_plan 收尾或用户确认 |
| `context.inject` | `off` / `auto` / `always` | `auto` | auto 仅计划态注入；always 有计划就注入；注入内容见下 |
| `context.maxSteps` | 正整数 | `20` | 超预算时折叠 completed 步骤，保留 active/pending |
| `approval.ttlSeconds` | 正整数 | `600` | 与 approval broker 的 10 分钟默认一致；超时视为拒绝 |
| `approval.clearContextOnAccept` | bool | `false` | 对应 Claude Code 的 `showClearContextOnPlanAccept` |
| `readOnlyShell.enabled` | bool | `true` | 计划态是否允许只读 shell；关闭则 bash 全拒绝 |
| `readOnlyShell.allow/deny` | 命令模式数组 | 内置保守白名单 | 仅 plan 态生效；deny 优先；未知命令转审批 |

### 2. 用户级最小配置与托管锁定

用户级 `~/.kiana/agent/settings.json` 只改默认行为：

```json
{
  "planning": {
    "planMode": "advisory",
    "plansDirectory": ".kiana/plans"
  }
}
```

托管策略 `/etc/kiana/managed-settings.json`（严格 schema，可锁定关键项）：

```json
{
  "planning": {
    "planMode": "strict",
    "tracking": "update_plan",
    "requireReconcile": true,
    "readOnlyShell": { "enabled": true }
  }
}
```

合并规则与 `permissions` 一致：托管/企业/用户/项目/本地逐层覆盖；`readOnlyShell.allow/deny` 取并集；`plansDirectory` 由更高优先层覆盖。managed 的 `planning` 字段纳入 `crates/kiana-config/src/settings/strict.rs` 的严格 schema，未知字段在 managed 层报诊断而不是静默忽略。

### 3. CLI 与环境变量

```bash
kiana --plan                      # 以计划态启动，等价 planning.planMode=approval
kiana --planning=advisory         # off/advisory/approval/strict
kiana --plans-dir .kiana/plans
kiana --permission-mode plan      # 兼容别名：planMode=approval + ReadOnly，帮助中标注 deprecated
```

```bash
KIANA_PLANNING=1                  # 只提供默认值，语义同 KIANA_CONTINUITY
KIANA_PLANNING_MODE=approval
KIANA_PLANS_DIR=/path/to/plans
```

环境变量与 continuity 保持同一套优先级：settings 对象优先作为默认，`KIANA_PLANNING` 总开关只给默认值，显式 `KIANA_PLANNING_MODE`/`KIANA_PLANS_DIR` 覆盖；杀开关（`KIANA_PLANNING=0`）必须能压过 settings 的启用，避免托管环境无法禁用。`--permission-mode plan` 只在迁移期保留，解析为 `planning.planMode=approval` 并同时把权限模式设为 ReadOnly；不要修改 `PermissionMode::as_str()` 的既有输出。

### 4. 命令与工具

```text
/plan [prompt]     进入计划态并可选带首条计划请求
/plan status       查看当前 revision、步骤状态、计划文件
/plan edit         打开计划文件（复用 ui.editor）
/plan approve      触发与审批菜单等价的审批
/plan off          退出计划态（未完成步骤时需确认）
/todos             打开任务清单面板
```

工具面（推荐全部作为会话注入工具，与 `task`/`yield`/`skill` 同层，不扩 `ToolName` 的 8-tool 线协议）：

```json
{
  "name": "update_plan",
  "description": "Update the session plan. At most one step may be in_progress.",
  "parameters": {
    "type": "object",
    "properties": {
      "explanation": { "type": "string" },
      "plan": {
        "type": "array",
        "minItems": 1,
        "items": {
          "type": "object",
          "properties": {
            "step": { "type": "string" },
            "status": {
              "type": "string",
              "enum": ["pending", "in_progress", "completed", "blocked"]
            }
          },
          "required": ["step", "status"]
        }
      }
    },
    "required": ["plan"]
  }
}
```

- `update_plan` 是主接口，参数与 Codex 对齐（`explanation` 可选、`plan` 必填、`step/status`）。
- `TodoWrite` 作为 Claude Code 风格的兼容别名，映射到同一 PlanState；`TaskCreate/TaskGet/TaskUpdate/TaskList` 如要兼容，也只做别名层，不引入第二套任务存储。
- `ExitPlanMode` 作为会话注入工具，handler 走计划审批；Anthropic OAuth 下保持原名（现有线名归一化表已包含该名称，`anthropic_messages.rs:134-141`）。
- 工具默认 active；`planning.tracking=off` 时才隐藏。`task` 工具保持现有的 `default_active=false` 语义不变（ADR-007），但计划态可以临时把它加入激活名单。

### 5. Agent frontmatter（计划子代理与 staged Work）

```yaml
---
name: planner
description: Read-only planning and staged implementation pipeline
tools: [read, ls, grep, find]
permissionMode: read-only
planning:
  produces: plan
  maxSteps: 12
stages:
  - name: plan
    owner: planner
    produces: [plan]
  - name: implement
    consumes: [plan]
    produces: [changed_files, test_evidence]
    exitCriteria:
      - tests_passed:cargo nextest run -p kiana-session
---
```

复用现有 agent 定义的来源优先级（builtin<plugin<user<project<policy<flag）和 `stages` 校验；`planning.produces: plan` 表示该子代理的输出进入 PlanState。内置 `plan` 子代理保留，只把它的纯文本输出升级为结构化 steps。

### 6. 持久化、兼容与版本化

- **PlanState**：新增 session custom entry `kiana.plan.state`，字段至少 `schemaVersion`、`planId`、`revision`、`title`、`steps[]`、`path`、`planMode`、`approved`；最后一个有效 revision 生效。读取时继续兼容 `plan-mode`（只导入 `enabled/approved/content/path`），新写入不再产生 `plan-mode`，避免双事实源。
- **计划文件**：`plansDirectory/<planId>.md`，frontmatter 带 `planId/revision/updatedAt`；正文由 steps 渲染。写文件用临时文件加 rename 的原子方式；写入失败只记诊断并保持 entry-only，不阻断会话。
- **审批事实**：`kiana.plan.approval.requested` / `kiana.plan.approval.resolved`，绑定 `approvalId + planRevision + stepsDigest`，首答胜出，默认 TTL 600 秒；审计可回放，超时按拒绝处理。
- **迁移**：`--permission-mode plan`、settings `permissions.mode: "plan"`、旧 `plan-mode` entry 都保留一个版本的兼容；文档标注 deprecated。任何 entry 格式变更走版本化迁移，不直接改已落盘字节（硬约束 #1）。
- **字节稳定**：settings/session entry 的 JSON 必须经 `kiana-json`（`stringify`/`normalize_numbers`/`sort_js_keys`）输出；计划 Markdown 不走 JSON 序列化，但 frontmatter 的键序固定。

### 7. 落地顺序

1. P0：统一 PlanState + `update_plan`（含 TodoWrite 别名）+ `/plan` 入口 + 计划态只读门 + 计划审批/ExitPlanMode + 计划/待办 UI。没有这组，计划只是扩展私有状态。
2. P1：计划文件持久化与 plansDirectory、每轮计划注入、模型侧纪律、步骤级进度、完成门禁、只读 shell 白名单、审批 broker 计划事实。
3. P2：Ctrl+G/`/plan edit`、plan 读取保护与压缩段的步骤化、Codex `update_plan` 兼容细节、Work↔plan 映射、checkpoint 与 plan revision 绑定。

## Kiana 独有能力

Kiana 目前没有已发布的、独家的“计划模式”功能；但它在计划周边有一组 Claude Code 和 Codex 都没有的硬设施，接通后可以形成差异化：

- **Work/Run 账本与验收门禁**：`WorkAcceptancePolicy::RequirePassed` 把 `Unverified` 视为失败（`crates/kiana-session/src/subagent/work.rs:120-138`），`acceptance.rs` 的 `file:`/`file_written:`/`tests_passed:` 家族必须锚定真实执行，UNVERIFIED 不算成功（`acceptance.rs:229-251`），`verify.rs` 还会对证据做哈希。把计划步骤绑定到这套验收，就能做到“计划步骤不是自述完成，而是有证据的完成”，比纯 todo 列表更强。
- **带类型的 staged Work 计划产物**：`AgentStage` 的 `owner/consumes/produces/exit_criteria/budget`（`crates/kiana-session/src/agent_definition/mod.rs:235-298`）和 `StageArtifact::Plan` 的非空 steps schema（`subagent/stages.rs:108-123`）已经能把计划作为流水线第一阶段的产物传给实现阶段，并带 review gate、token budget、超时（`work_stages.rs:19-176`）。把普通会话的计划接入这套结构，就是“计划即 Work 流水线”的差异化。
- **保护用户修改的 checkpoint/`restore`**：私有 git shadow 加 agent 写入 ledger，恢复时只写回 agent 最后写过的内容，用户改过的文件记入 `skipped_user_edits`（`checkpoint/mod.rs:53-90`，`checkpoint/ledger.rs:4-6,165`）。计划执行中的多步回滚可以复用这套语义，而不是覆盖用户手工修改。
- **append-only 审批事实**：`kiana.approval.*` 的首答胜出、`argsDigest` 绑定、10 分钟 TTL、派生 `awaiting_approval`（`approval_broker.rs:1-60,34,259`）。计划审批可以直接继承这套审计与恢复模型。
- **跨进程执行声明与后台任务日志**：execution claims、checkpoint、durable background journal（`continuity.rs`，`background/mod.rs:1-60`）让长计划在进程重启后仍能解释“哪一步在跑、哪个后台任务属于它”，这是纯 TUI 计划器不具备的。
- **计划读取剪枝保护与压缩恢复**：`ProtectedToolMatcher::PlanRead`（`pruning.rs:74,121-133`）和 `## Plan` 恢复段（`recovery.rs:370-400`）已经保证计划内容不会被工具结果预算误删，也能跨压缩恢复。
- **Work 上下文注入**：`<work-context>` 注入 objective/constraints/acceptance/runs/evidenceCount（`work_context.rs:810-922`），可以作为计划上下文的宿主，把计划步骤与 Work 验收放在同一条请求里。

这些能力的共同点是“可验证、可恢复、可审计”。如果按上面的配置形态把 PlanState、`update_plan`、审批和 Work 账本接通，Kiana 可以主打“计划即可执行、可验收的 Work”，而不是再做一个只显示 checklist 的计划模式；但在接通之前，它们在产品层面都还只是相邻积木，不能算作业已完成的计划功能。
