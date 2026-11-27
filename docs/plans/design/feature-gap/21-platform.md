# Work/Agent 平台（Kiana 差异化）

## 现状

Kiana 已经有一套以 Work 为中心的多代理运行骨架：`WorkHeader` 是唯一权威（work_uid / work_id / objective / acceptance_criteria / state / active_run_id / runs），持久账本 `kiana.work_records` 用事务方式分配 `nextWorkId`，并保证同一 Work 至多一个活跃 Run（`crates/kiana-session/src/subagent/work_store.rs:980` WorkHeader、`:1009` active_run_id、`:1714` begin_run、`~:393` can_append）；`task` 内置工具把子代理委派建成真实 Work（强制 `acceptance_criteria`、`RequirePassed`、后台走队列），但默认不激活（`crates/kiana-session/src/subagent/task_tool.rs:181`、`:245`）。验收入口、审批回执、隔离工作区、分阶段流水线、启动扫尾都已打通（`crates/kiana-session/src/agent_session/mod.rs:2435` verify_work、`crates/kiana-session/src/subagent/verify.rs:137`、`crates/kiana-session/src/subagent/isolation.rs:76`、`crates/kiana-session/src/agent_session/work_stages.rs:58`、`crates/kiana-session/src/sdk.rs:845-890`），但产品化入口明显落后：continuity 默认全关，`--agents` 与插件代理源没有生产接线，frontmatter 的 effort / mcpServers / hooks / memory / background 只进 profile hash 不生效，delegation 固定 Headless（Ask→Deny），Work 审批没有 TUI，Work 事件 sink 没有生产调用方，pause/resume 与 plan mode 没有用户入口。总体判断是“内核成熟、默认关闭、表面入口稀缺”，最关键的缺口不是再补抽象，而是让用户能配置、看见并批准 Work/子代理。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状（✅完整 / 🟡部分 / ⚪stub / ❌缺失） | 证据 | 优先级（P0 没有就不算可用的编码 agent / P1 达到两者水平 / P2 差异化或锦上添花） | 工作量（S/M/L） | 建议做法 |
|---|---|---|---|---|---|---|---|
| Work 抽象（持久工作单元） | 无独立 Work 身份，只有 Task/子代理与会话 | 无 Work 抽象，只有会话与云任务（参照细节待确认） | ✅完整 | `crates/kiana-session/src/subagent/work_store.rs:980`（WorkHeader 字段集）、`:765`（WorkRecord） | P1 | S | 保持；在 `/work status` 与文档中把 objective / acceptanceCriteria / work_uid 摆到用户面前 |
| Run 抽象（单活跃 Run + 历史） | 无对应概念 | 无对应概念 | ✅完整 | `work_store.rs:1009`（active_run_id）、`:1714`（begin_run）、`~:393`（can_append 拒绝第二个活跃 Run） | P1 | S | 保持；RPC/SDK 暴露 work.runs 查询 |
| Agent 抽象（父子代理独立实例） | ✅ Task 子代理有独立上下文与工具集 | 单代理循环，无子代理（参照细节待确认） | ✅完整 | `crates/kiana-session/src/subagent/runner.rs:213`（Agent::new）、`crates/kiana-agent-core/src/agent.rs:472`（AgentListener） | P0 | S | 保持 |
| Context 抽象（Work 作用域上下文投影） | 子代理独立上下文；主会话压缩 | 无 Work 作用域 | ✅完整 | `crates/kiana-session/src/work_context.rs:370`（scope_projection）、`:501`（resolve_scope）；`crates/kiana-session/src/agent_session/request.rs:259`（prepare_request 先 refresh/check scope） | P1 | M | 保持；scope 失败时给用户可读诊断而不是静默拒绝请求 |
| Agent 运行事件流（消息/工具增量） | ✅ 流式消息与工具事件 | ✅ JSONL / exec --json 事件流（参照细节待确认） | ✅完整 | `crates/kiana-session/src/agent_session/types.rs:154`（AgentSessionEvent，含 message_update / tool_execution_*）、`crates/kiana-session/src/agent_session/mod.rs:1569`（subscribe）；`crates/kiana-coding-agent/src/app.rs:2744-2766`（daemon 订阅） | P0 | S | 保持 |
| 子代理进度内联展示 | ✅ 父会话内联显示子代理工具调用与进度 | 无子代理（不适用） | 🟡部分 | `crates/kiana-session/src/subagent/runner.rs:233`（子 Agent listener 只落盘/计 usage，不转发父事件）；`crates/kiana-session/src/subagent/transcript.rs:276`（record_spawn_in_parent 只写 link 条目） | P1 | M | 把子 Run 事件映射成父 `tool_execution_update` 或新增 `subagent_*` 事件，TUI 渲染 Task 卡片 |
| Work 创建/切换/列表/状态/运行历史 | ✅ `/agents` 与任务视图（参照细节待确认） | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/panel_commands.rs:111`（WORK_COMMAND_USAGE）、`:176`（execute_work）；`crates/kiana-session/src/agent_session/mod.rs:2291`（create_work）、`:2346`（work_headers）、`:2359`（work_runs） | P1 | S | 保持；补 `/work resume` 与 `/work graph` |
| Work 提交（submit） | 无 | 无 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2375`（submit_work） | P1 | S | 保持 |
| Work 验收（verify / accept / reject） | 无验收门，子代理自称完成 | 无验收门 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2435`（verify_work）；`crates/kiana-session/src/subagent/verify.rs:137` | P1 | M | 保持；UI 用 verdict + reasons 展示，不只显示状态 |
| 强制接受 + 理由审计 | 无 | 无 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2639`（force_accept_work）、`:2713`（record_work_verification_audit） | P2 | S | 保持；`--force` 需在 TUI 二次确认 |
| Work 关闭/归档 | 无 | 无 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2742`（close_work） | P2 | S | 保持 |
| Work fork | 无 | 无 | ✅完整 | `crates/kiana-session/src/subagent/work_store.rs:1746`（fork_work）；`crates/kiana-session/src/agent_session/mod.rs:2779` | P2 | M | 暴露到 `/work fork` 与 RPC；说明 work_uid 不变、lineage 记录 |
| Work 恢复（recover_work，审批优先） | ✅ 会话 resume | ✅ `codex resume`（会话级，参照细节待确认） | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:3028`（recover_work）；`work_store.rs:912`（NeedsManualReconciliation） | P1 | M | 保持；加 `/work recover` 入口与启动摘要 |
| Work/子代理暂停与继续（pause/resume） | ❌ 无暂停，只有后台任务停止 | ❌ 无暂停（参照细节待确认） | 🟡部分 | `crates/kiana-session/src/agent_session/subagent.rs:504`（resume_work）、`:524`（resume_work_with_options）；`work_store.rs:898`（WorkLifecycle 无 Paused） | P1 | M | 增加 Paused 状态，取消时保留 resume 锚点；`/work pause` / `/work resume` |
| 同一 Work 并发 Run | 不适用 | 不适用 | ❌缺失 | `work_store.rs:1009`（active_run_id 单值）、`~:393`（can_append 拒绝） | P2 | M | 先不做；文档明确“单 Work 单活跃 Run”，并行放到不同 Work |
| Work 图视图（依赖/派生） | 无 | 无 | 🟡部分 | `crates/kiana-session/src/subagent/work_graph.rs:370`（WorkGraphView）、`:377`（for_session）；无 RPC/panel/SDK 消费方 | P2 | M | 接 `/work graph` 与 SDK 导出 |
| 计划模式（Plan） | ✅ Plan Mode：只读规划、批准后执行 | 只读计划（参照细节待确认） | ⚪stub | `crates/kiana-session/src/agent_session/mod.rs:1710`（set_plan_state）、`:1715`（plan_state）、`plan_artifacts.rs:261`；`crates/kiana-core/src/slash_commands.rs:114` 无 /plan；`crates/kiana-coding-agent/src/cli/args.rs` 仅扩展示例出现 --plan | P1 | L | `/plan` 进入只读工具集，退出时走审批；复用 permission_mode 与 approval broker |
| 连续性开关（continuity） | 依赖会话 resume/compact，无同构开关 | 依赖会话 resume | ✅完整 | `crates/kiana-session/src/continuity.rs:109`（from_env）、`:211`（from_settings）；`crates/kiana-session/src/sdk.rs:787`（接线） | P1 | S | 默认关闭合理，但首次启用 Work/后台时给一次提示 |
| 持久账本（kiana.work_records） | 无 | 无 | ✅完整 | `work_store.rs:1-16`（模块文档：version=2、nextWorkId、records、works）、`~:2015`（allocate_work_id） | P1 | M | 保持；提供导出/诊断命令与账本损坏恢复说明 |
| 跨进程单写者 | 无 | 无 | ✅完整 | `crates/kiana-session/src/durable_store.rs:27`（owner.json）、`:28`（owner.lock，flock LOCK_EX/LOCK_NB） | P2 | S | 保持 |
| 启动扫尾（Work/后台/隔离） | 无 | 无 | ✅完整 | `crates/kiana-session/src/sdk.rs:845-890`（recover_work → sweep_background_tasks → sweep_subagent_workspaces）；`agent_session/mod.rs:3246`（reconcile_background_work） | P2 | M | 保持；启动时打印扫尾摘要 |
| 手动对账（NeedsManualReconciliation） | 无 | 无 | ✅完整 | `work_store.rs:912`；`agent_session/mod.rs:3028`（写 outcome_unknown） | P2 | S | 保持；`/work status` 显著标红 |
| task 工具（前台委派） | ✅ Task 工具 | 无子代理 | ✅完整 | `crates/kiana-session/src/subagent/task_tool.rs:156`（create_task_tool_definition）、`:245`（run_delegation）、`:181`（default_active=false） | P0 | M | 产品上决定默认开启；至少首启提示 `--tools +task`，否则多代理等于不存在 |
| 强制验收标准 | 无（子代理只回文本） | 无 | ✅完整 | `task_tool.rs:190`（schema required acceptance_criteria, minItems 1）、`:245`（RequirePassed） | P1 | S | 保持；在 task 描述里明确“缺标准会被拒绝” |
| 后台委派与队列 | ✅ 后台任务 | ✅ codex cloud 远端任务（参照细节待确认） | ✅完整 | `crates/kiana-session/src/agent_session/subagent.rs:298`（..._in_background）；`crates/kiana-session/src/background/mod.rs:62`（DEFAULT_BACKGROUND_CONCURRENCY=8）、`:583`（start_local）；`work_store` Queued 状态 | P1 | M | 保持；补 per-session 并发与 `/tasks` 取消 |
| 后台通知（at-least-once） | ✅ 完成通知 | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/background/durable.rs:15`（幂等键 task_id + terminal_seq）、`:216`（RecordDelivery）、`:354`（take_notifications）；`continuity.rs:580` | P2 | M | 保持；TUI 用 toast/通知中心消费 |
| 后台任务取消 | ✅ 可停止后台任务 | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:3370`（cancel_background_task） | P2 | S | 接到 `/tasks` 选择器的停止键 |
| 并行工具执行 | ✅ 并行工具调用 | ✅ 并行工具调用（参照细节待确认） | ✅完整 | `crates/kiana-agent-core/src/agent_loop.rs:2020`（execute_tool_calls_parallel）、`:2780`（join_all_ordered）；`agent.rs:533`（toolExecution 默认 parallel） | P0 | S | 保持 |
| 每会话/每前台并发上限 | ✅ 子代理并发有上限（默认值参照细节待确认） | 参照细节待确认 | 🟡部分 | `crates/kiana-session/src/background/mod.rs:62-80` 只有进程级信号量；无 per-session / per-Work 限制 | P1 | M | 设置项 `background.perSessionMaxConcurrent` 与 `work.maxConcurrentRunsPerSession`，信号量按会话分桶 |
| 嵌套委派（子代理再调 task） | 受限深度（具体深度参照细节待确认） | 无子代理 | ❌缺失 | `task_tool.rs:403`（is_delegation_tool_name 排除 task，ADR-007）；`crates/kiana-session/src/agent_session/subagent.rs:29`（subagent_parent_context 过滤委派工具） | P2 | M | 暂不做；若做需深度上限、Work 树预算与环检测 |
| 子代理 transcript 独立落盘 | ✅ 子代理 transcript | 不适用 | ✅完整 | `crates/kiana-session/src/subagent/transcript.rs:36`（SubagentLink）、`:276`（record_spawn_in_parent） | P2 | S | 保持；提供查看子会话的入口 |
| 结构化产出回传（yield contract） | 子代理最终消息 | 不适用 | ✅完整 | `crates/kiana-session/src/subagent/runtime.rs:174`（yield_contract 字段）、`runner.rs:201-204`（create_yield_tool_with_state）、`:287`（assembler_output） | P1 | S | 保持；task schema 文档化 yield 结构 |
| Markdown 代理定义（frontmatter） | ✅ `.claude/agents/*.md` | ❌ 无子代理定义（AGENTS.md 只是项目说明） | ✅完整 | `crates/kiana-session/src/agent_definition/mod.rs:1-30`（字段表）、`:252`（AgentDefinition） | P1 | M | 保持；字段名与语义和 Claude Code 对齐并写迁移说明 |
| 代理来源优先级（builtin/plugin/user/project/policy/flag） | user/project/CLI | 不适用 | 🟡部分 | `agent_definition/mod.rs:440`（AgentDefinitionLoader）、`:469`（with_default_roots 仅 User/Project/Policy）；`:494`（add_plugin_dir）、`:499`（add_flag_json）无生产调用方 | P1 | M | SDK 初始化时接线 plugin 目录与 `--agents` JSON，来源优先级按现有顺序 |
| `--agents` / 内联代理 | ✅ `--agents` JSON | 不适用 | ⚪stub | `agent_definition/mod.rs:499`（add_flag_json 仅测试 `:1748`）；`crates/kiana-coding-agent/src/cli/args.rs:736-809` 无 --agents | P1 | S | CLI 增加 `--agents <json|@file>`，SDK 暴露 agentDefinitions |
| 插件代理源 | ✅ 插件可带 agents | 不适用 | ⚪stub | `agent_definition/mod.rs:494`（add_plugin_dir 无生产调用方） | P2 | M | 插件清单声明 agents 目录，loader 接线并做冲突诊断 |
| 内置代理配置（general-purpose/explore/plan/reviewer） | ✅ 内置 general-purpose/Explore/Plan | 不适用 | ✅完整 | `agent_definition/mod.rs:1274`（builtin_agent_definitions）、`:1272`（REVIEWER_AGENT_NAME） | P1 | S | 保持；reviewer 直接用于独立验证器 |
| 每代理模型（model，Inherit/精确） | ✅ model 字段 | 不适用 | ✅完整 | `crates/kiana-session/src/agent_session/subagent.rs:128`（resolve_subagent_model，未知模型显式报错） | P1 | S | 保持 |
| maxTurns | ✅ maxTurns | 不适用 | ✅完整 | `crates/kiana-session/src/subagent/runtime.rs:693-714`（max_turns 判定与 terminal） | P1 | S | 保持 |
| initialPrompt + skills 注入 | ✅ skills 预加载 | 不适用 | ✅完整 | `runtime.rs:792`（seed_initial_prompt）、`:666-673`（skills prompt 注入） | P2 | S | 保持 |
| permissionMode | ✅ permissionMode | ✅ approval modes（参照细节待确认） | ✅完整 | `agent_definition/mod.rs:1256`（parse_permission_mode）；`runtime.rs:595`（消费） | P1 | S | 保持；与 Work 审批策略的叠加规则写清 |
| effort | ✅ effort 字段（参照细节待确认） | ✅ reasoning effort（参照细节待确认） | ⚪stub | `AgentDefinition.effort` 仅进 profile hash（`crates/kiana-session/src/subagent/work.rs:1240-1250`）；`runtime.rs:174-202` 无 effort 字段 | P2 | S | 映射到 thinking_level / 模型参数 |
| mcpServers | ✅ mcpServers 字段 | ✅ MCP servers（config.toml） | ⚪stub | 同上，`SubagentRuntimeOptions` 无 mcp_servers，runtime 不消费 | P1 | L | 先支持“继承父会话 MCP”，再做每代理覆写与连接隔离 |
| hooks | ✅ hooks 字段 | 有限（notify 等，参照细节待确认） | ⚪stub | 同上，仅进 profile hash | P2 | M | 复用父会话 hook 运行器，按 frontmatter 过滤允许的事件 |
| memory | ✅ memory 字段 | ❌ | ⚪stub | 同上，仅进 profile hash | P2 | M | 定义 user/project memory scope 并注入子代理 system prompt |
| background（代理级默认前后台） | ✅ background 字段 | 不适用 | ⚪stub | `AgentDefinition.background` 未进入 task 默认值（`task_tool.rs:245` 用 WorkOptions::default） | P2 | S | task 工具读取定义 background 决定前后台，请求可覆盖 |
| 工具收窄（tools/disallowedTools） | ✅ tools 字段 | 有限（参照细节待确认） | ✅完整 | `runtime.rs:576-582`（tools 与 parent allowed 求交）、`:1056`（disallowed 过滤）；`crates/kiana-session/src/subagent/tool_pool.rs:252` | P0 | S | 保持；文档给 `+task` 与收窄示例 |
| 工作区隔离（shared/worktree/cow-clone） | ✅ worktree 隔离（参照细节待确认） | ✅ sandbox：read-only/workspace-write（参照细节待确认） | ✅完整 | `crates/kiana-session/src/subagent/isolation.rs:76`（IsolationMode）、`:633`（overlayfs）、`:693`（reflink）、`:289/354`（retained 所有权）、`:1577`（sweep_ownership_records） | P1 | L | 保持；暴露 `isolation` 配置与“有改动则保留”的提示 |
| 外部 ACP / agent CLI 集成 | ✅ 可通过 CLI/插件接外部 agent | ✅ MCP/CLI（参照细节待确认） | ❌缺失 | 仓库内无 ACP client 接入点；子代理 runtime 是唯一 agent 边界（`runtime.rs:174`） | P2 | L | 以子代理 runtime 为边界实现 ACP client adapter |
| 虚拟模型路由 | 无直接对应（模型选择器） | 无 | ✅完整 | `crates/kiana-session-core/src/virtual_models.rs:106`（VIRTUAL_MODEL_STATE_ENTRY）、模块文档 `:15-63`（注册→route→recompose→状态落条目） | P2 | M | 保持；写一条端到端示例 |
| 审批代理（approval broker） | ✅ 权限弹窗 | ✅ approval modes | ✅完整 | `crates/kiana-session/src/agent_session/approval.rs:231-442`；`runtime.rs:1114-1198`（broker 挂起与决定） | P1 | M | 保持；但 task 产品路径固定 Headless，需接线 Interactive |
| 审批绑定/回执 | 部分（弹窗决策） | 参照细节待确认 | ✅完整 | `runtime.rs:202`（approval_binding）、`:1132`（approval_id）、`:1264`（send receipt）；`crates/kiana-session/src/subagent/result.rs:452`（ToolReceipt） | P2 | M | 保持；`/work approvals` 展示回执摘要 |
| 主会话权限卡片（Ask） | ✅ 权限卡片 | ✅ 审批提示 | ✅完整 | `crates/kiana-session/src/agent_session/types.rs:320/339`（permission_requested 带 approval_id）；`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:61`（show_permissions_selector） | P0 | M | 保持 |
| Work 审批 TUI | ✅ 子代理权限请求冒泡到父会话 | 参照细节待确认 | ❌缺失 | `crates/kiana-session/src/panel_commands.rs:403`（format_work_approvals 仅文本）；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs:1-100` 只转发 /work，无 Work 审批卡片 | P1 | M | 复用 permissions 选择器；订阅审批事件生成 Work 卡片并回填决定 |
| `/permissions` 面板 | ✅ | 参照细节待确认 | ✅完整 | `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:490`（set_permission_mode） | P2 | S | 保持 |
| 验收族与执行回执 | 无 | 无 | ✅完整 | `crates/kiana-session/src/acceptance.rs:61`（AcceptanceFamily）、`:137`（ExecutionRecord）、`:229`（evaluate_acceptance）、`:33`（50KB 读上限） | P1 | M | 保持 |
| 证据摘要 + git revision | 无 | 无 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2435`（verify_work 校验 evidence digest 与 workspace revision） | P1 | M | 保持 |
| 独立验证器（重跑测试/反伪造） | 无（模型自证） | 无 | ❌缺失 | `crates/kiana-session/src/subagent/verify.rs` 模块文档：只重算持久化证据，不重执行；`acceptance.rs` 的 tests_passed 锚定真实 shell，但同一 shell 可自报 | P1 | L | 独立 verifier 子代理 + 干净 worktree 重跑；tests_passed 读退出码与结构化报告 |
| 验收审计先于状态迁移 | 无 | 无 | ✅完整 | `crates/kiana-session/src/agent_session/mod.rs:2713`（record_work_verification_audit 写 `kiana.work.verification` 后才迁移） | P2 | M | 保持 |
| 未验证/强制接受状态机 | 无 | 无 | ✅完整 | `agent_session/mod.rs:2639`（UserAcceptedUnverified + `kiana.work.user_acceptance`） | P2 | M | 保持；导出审计报表 |
| `/work` 命令 | ✅ `/agents` / 任务视图（参照细节待确认） | 无斜杠命令（参照细节待确认） | ✅完整 | `crates/kiana-session/src/panel_commands.rs:111`（WORK_COMMAND_USAGE）、`:176`（execute_work） | P1 | M | 补 resume/pause/graph/recover 子命令 |
| `/tasks` 面板 | ✅ 后台任务列表 | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/panel_commands.rs:704`（format_tasks）；`commands/panels.rs` 打开选择器 | P2 | S | 保持 |
| `/restore`（检查点恢复） | ✅ `/rewind` 可选任意检查点 | 参照细节待确认 | 🟡部分 | `panel_commands.rs:114`（RESTORE_COMMAND_USAGE 仅 [confirm]）、`:527-600`（execute_restore 只恢复最新） | P2 | M | 支持列出检查点并选择；复用 continuity checkpoints |
| RPC work.* | — | ✅ app-server JSON-RPC（参照细节待确认） | ✅完整 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392/1406/1419/1438/1451/1498`（approvals/approve/deny/verify/accept/reject） | P2 | M | 补 work.create/list/submit/close/graph |
| SDK Work API | Claude Agent SDK 无 Work | Codex SDK 无 Work | ✅完整 | `crates/kiana-coding-agent/src/sdk_exports.rs:524-525`（WorkOptions/WorkRecord/WorkRequest/WorkResult/WorkStore/WorkTerminal/WorkVerdict/WorkVerification/verify_work） | P1 | M | 补 WorkEvent/WorkEventSink/WorkHeader/WorkGraphView 导出 |
| WorkEventSink 对外 | 子代理进度事件 | 无 | 🟡部分 | `crates/kiana-session/src/subagent/work.rs:670`（WorkEventSink）、`:1141`（with_event_sink）无生产调用方；`work_lifecycle.rs:317-329` 已 emit Created/Started | P1 | M | SDK/RPC 注册 sink，事件映射到 AgentSessionEvent 或 work.event 通知 |
| CLI work/subagents 子命令 | ✅ claude agents/task CLI（参照细节待确认） | ✅ codex cloud 子命令 | ❌缺失 | `crates/kiana-coding-agent/src/cli/args.rs:736-809`（help 无 work/agents 子命令、无 --agents） | P2 | M | 增加 `kiana work list/status/verify/accept`、`kiana agents list` |
| 与 Claude Code agents 语义对齐 | — | — | 🟡部分 | 字段大部分同名（`agent_definition/mod.rs:1-30`），但并发上限、嵌套深度、resume 参数名「参照细节待确认」，且 effort/mcpServers 等未生效 | P2 | S | 写对照表并标注差异；先让已解析字段生效 |
| 与 Codex 审批/沙箱语义对齐 | — | — | 🟡部分 | 审批与沙箱可类比（`isolation.rs:76`、`approval.rs`），但 approval mode 名称/粒度差异「参照细节待确认」 | P2 | S | 写对照表，给出映射建议 |
| Codex 风格云端任务 | ❌（有 GitHub Actions 集成，不是云端任务） | ✅ `codex cloud` | ❌缺失 | 仓库无远端任务后端/凭据/沙箱上传实现 | P2 | L | 先做本地 Work；云端另立子系统，不塞进本模块 |

## 用户现在怎么配置

现有入口全部真实存在，但分散在六种载体里：

1. **设置文件（三层）**：全局 `<agent_dir>/settings.json`（默认 `~/.kiana/agent/settings.json`，agent dir 可用 `KIANA_CODING_AGENT_DIR` 改），项目 `<cwd>/.kiana/settings.json`，本地权限 `<cwd>/.kiana/settings.local.json`。见 `crates/kiana-config/src/settings/storage.rs:92-112` 与 `crates/kiana-core/src/config.rs:178`、`:1638`。
2. **`continuity` 键**：支持 `true`、`false` 或对象 `{enabled, dir, execution, checkpoints, background, work, acceptance}`；默认全关；环境变量 `KIANA_CONTINUITY`（总开关）、`KIANA_CONTINUITY_DIR`、`KIANA_CONTINUITY_EXECUTION/CHECKPOINTS/BACKGROUND/WORK/ACCEPTANCE`。见 `crates/kiana-session/src/continuity.rs:109`、`:211`；env 相对 settings 基本只具备“关闭”能力（`env_kill_switch`），纯 env 路径可直接开启。
3. **`defaultTools` 与 CLI 工具开关**：settings 的 `defaultTools` 与 `--tools/-t`、`--exclude-tools/-xt` 按 ConcatDedup 合并（`crates/kiana-config/src/settings/mod.rs:3334`；`crates/kiana-coding-agent/src/cli/args.rs:424`、`:431`）。task 不是默认激活，必须 `--tools +task` 或写进 `defaultTools`（`crates/kiana-session/src/subagent/task_tool.rs:181`）。
4. **代理定义 Markdown**：`<agent_dir>/agents/*.md`、`<cwd>/.kiana/agents/*.md`、`/etc/kiana/agents/*.md`，YAML frontmatter 字段见 `crates/kiana-session/src/agent_definition/mod.rs:1-30`（model/effort/permissionMode/mcpServers/hooks/skills/maxTurns/memory/background/isolation/initialPrompt/omitClaudeMd/stages 等）。
5. **后台并发**：`KIANA_BACKGROUND_CONCURRENCY`（默认 8，进程级），见 `crates/kiana-session/src/background/mod.rs:62-80`。
6. **命令与协议**：`/work list|create|use|status|runs|submit|verify|accept [--force --reason]|reject|close|archive|fork|approvals|approve|deny|legacy|clear`、`/tasks`、`/restore [confirm]`、`/permissions`（`crates/kiana-session/src/panel_commands.rs:111`、`:114`）；RPC `work.approvals/approve/deny/verify/accept/reject`（`crates/kiana-rpc-print/src/rpc_mode.rs:1392-1512`）；SDK `create_work/submit_work/verify_work/force_accept_work`（`crates/kiana-coding-agent/src/sdk_exports.rs:524-525`）。

当前问题：

- **没有“一处看全”的配置视图**：开关横跨三层 settings、env、CLI、frontmatter、斜杠命令、RPC、SDK；`continuity` 与 `defaultTools` 必须同时配好，否则 Work 账本与 task 工具都不存在。
- **默认为零**：continuity 全关、task 不激活、Work 审批固定 Headless（`task_tool.rs:245` 注释：Ask→Deny，审批传输未接线），用户不做两步手工配置就体验不到多代理。
- **frontmatter 静默无效**：effort、mcpServers、hooks、memory、background 被解析、进 profile hash，但 `SubagentRuntimeOptions` 没有对应字段（`crates/kiana-session/src/subagent/runtime.rs:174-202`），写错或写了没效果都无提示。
- **没有 per-agent / per-Work 的预算入口**：`WorkRequest.token_budget`、`timeout_seconds` 存在（`crates/kiana-session/src/subagent/work.rs:184`、`:187`），但 task schema 没有对应参数，只能 SDK 构造；timeout 仅在 Work 内部生效（`work_lifecycle.rs:768`）。
- **并发只有进程级**：无 per-session / per-Work 上限，后台队列（`background/mod.rs:583`）对单会话可无限占满。
- **审批只能文本命令**：`/work approvals` + `/work approve|deny`，交互式界面没有 Work 审批卡片；task 委派的权限请求不会冒泡到父会话。
- **CLI 缺口**：没有 `kiana work ...`、`kiana agents ...`、`--agents`；headless/CI 只能走 RPC 或 SDK。
- **文档过时**：`docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md` 称 `work.approve/deny` RPC 未实现，实际 `rpc_mode.rs:1406-1435` 已实现；以代码为准。

## 建议的配置形态

延续现有 `settings.json` + agent Markdown 体系，不另造配置系统。原则：**Work 是一等配置键；agent frontmatter 要么生效、要么在加载时明确报错；环境变量只做运维级覆盖/关闭**。

建议的全局或项目 `settings.json`：

```json
{
  "continuity": {
    "work": true,
    "background": true,
    "checkpoints": true
  },
  "defaultTools": ["+task"],
  "work": {
    "approval": "interactive",
    "timeoutSeconds": 1800,
    "tokenBudget": 200000,
    "maxConcurrentRunsPerSession": 4,
    "verification": {
      "requireEvidence": true,
      "requireGitRevision": true,
      "independentVerifier": "reviewer"
    }
  },
  "background": {
    "maxConcurrent": 8,
    "perSessionMaxConcurrent": 2
  }
}
```

说明：

- `work`、`background` 是新增键，但沿用现有 settings 的三层覆盖与 `continuity` 的对象式写法；`continuity.work`/`continuity.background` 仍是总开关，`work`/`background` 只在其开启后生效。
- `work.approval` 映射 `WorkApproval`（`crates/kiana-session/src/subagent/work.rs`），`interactive` 时需要审批传输（RPC/TUI）已接线；未接线时回退 Headless 并在启动诊断里说明，而不是静默 Ask→Deny。
- `work.timeoutSeconds` / `work.tokenBudget` 下推到 `WorkRequest`（`work.rs:184-187`），并让 task schema 暴露可选参数。
- `work.maxConcurrentRunsPerSession` 与 `background.perSessionMaxConcurrent` 在后台调度器按会话分桶（当前只有进程级 `Semaphore`，`background/mod.rs:62-80`）。
- `work.verification.independentVerifier` 指定内置 `reviewer` 或用户定义的只读代理；没有配置时保持现有“只重算证据”的语义。

Agent 定义示例（所有字段都必须生效或报错）：

```markdown
---
name: reviewer
description: 只读审查，跑测试但不改代码
tools: read, grep, bash
disallowedTools: write, edit
model: inherit
effort: high
permissionMode: plan
maxTurns: 20
background: false
isolation: worktree
mcpServers: []
hooks: []
memory: project
initialPrompt: |
  你是审查者。只报告问题，不修改文件。
stages:
  - id: review
    consumes: [diff]
    produces: [review-report]
    exitCriteria: "无 P0/P1 问题"
    budget: { maxTurns: 10, tokenBudget: 50000, timeoutSeconds: 600 }
---
```

CLI 与斜杠命令建议：

```bash
kiana --agents ./agents/reviewer.md -t +task        # 内联/文件代理定义
kiana work list                                     # Work 列表（work_uid + objective + state）
kiana work status <work-id>
kiana work verify <work-id>
kiana work accept <work-id> --force --reason "..."
kiana agents list                                   # 合并 builtin/user/project/policy/flag 后的生效视图
```

```text
/plan                    进入只读规划，退出时审批
/work resume <work-id>   从 resume 锚点继续（需要 Paused/Failed 状态）
/work pause <work-id>
/work graph              展示 Work/Run 派生关系
/work approvals          在 TUI 里以卡片呈现，批准/拒绝后写回执
```

同时补三项“可诊断性”：

1. 启动时打印生效配置摘要（continuity 各子项、task 是否激活、work approval 模式、并发上限）；
2. agent 加载时对未实现字段给出 warning（而不是接受后不生效）；
3. `/work status` 显示 scope 投影状态、验收 verdict、证据摘要与 git revision，降低“为什么被拒”的排查成本。

## Kiana 独有能力

- **持久 Work 身份与账本**：`kiana.work_records` 是跨会话、跨进程的权威账本，`nextWorkId` 事务分配，`work_uid` 在 fork 后稳定，每个 Run 有独立记录（`work_store.rs:980`、`:1714`、`:1746`、`~:2015`）。Claude Code/Codex 都没有同构概念。
- **验收门（Verification Gate）**：冻结验收标准 + 证据摘要复核 + git workspace revision + 审计条目先于状态迁移；未验证保持 Submitted，强制接受写 `kiana.work.user_acceptance`（`agent_session/mod.rs:2435`、`:2639`、`:2713`）。
- **审批优先的恢复与手动对账**：`recover_work` 先处理审批，再判断执行是否完整；执行结果不明写 `outcome_unknown` 并进入 `NeedsManualReconciliation`，不猜成功（`agent_session/mod.rs:3028`、`work_store.rs:912`）。
- **全绑定审批与执行回执**：approval_id、approval_binding、工具 receipt（args_sha256/output_sha256/seq）形成可审计链（`runtime.rs:202`、`:1132`、`:1264`；`subagent/result.rs:452`）。
- **Work 作用域上下文**：focus marker、scope projection、Work 级 checkpoint 摘要；scope 失败时零 provider 请求（`work_context.rs:370`、`:501`；`agent_session/request.rs:259`）。
- **跨进程单写者 + 启动三连扫尾**：`owner.json`/`owner.lock` flock 保证一个目录一个 `SessionImpl`；启动依次 recover_work、sweep_background_tasks、sweep_subagent_workspaces（`durable_store.rs:27-28`；`sdk.rs:845-890`）。
- **声明式分阶段流水线 + 审查门**：`stages` 的 consumes/produces/exitCriteria/budget，review stage 默认只读 reviewer，且要求 shared isolation（`agent_definition/mod.rs:233`、`:224`；`work_stages.rs:58`）。
- **有界后台队列 + 持久 journal + at-least-once 通知 + 双账本对账**：进程级信号量、Queued 状态、幂等键 `(task_id, terminal_seq)`、与 Work 账本 reconcile（`background/mod.rs:62`、`:583`；`background/durable.rs:15`、`:216`；`agent_session/mod.rs:3246`）。
- **worktree / cow-clone 隔离且“有改动则保留”**：reflink 或 overlayfs，隔离所有权记录与启动清理（`isolation.rs:76`、`:633`、`:693`、`:289/354`、`:1577`）。
- **运行时盖章证据**：`tests_passed` 必须匹配真实 shell 执行，文件读取有 50KB 上限，验收只判断不修复（`acceptance.rs:33`、`:61`、`:137`、`:229`）。
- **虚拟模型路由**：虚拟模型只存在于选择层，路由后下游只见物理模型，状态写入 `kiana.virtual-model-state` 条目并可跨请求恢复（`kiana-session-core/src/virtual_models.rs:106` 与模块文档 `:15-63`）。
