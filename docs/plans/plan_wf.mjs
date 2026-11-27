export const meta = {
  name: 'kiana-roadmap-plan',
  description: 'Kiana 对齐 Codex/Claude Code 的完整实施方案：每个工作包写验收条件与可抄源码映射，对抗核查后汇总',
  phases: [
    { title: 'Draft', detail: '每个工作包：找可抄源码 + 写验收条件 + 切 codex 任务' },
    { title: 'Verify', detail: '对抗核查路径、验收可测性并就地修正' },
    { title: 'Synthesize', detail: '总方案、里程碑门禁、覆盖矩阵' },
  ],
}

const M = 'workbuddy/deepseek-v4.1-flash[1m]'
const OUT = '/tmp/kplan/plan'
const FG = '/tmp/kplan/feature-gap'
const REF = '/home/ctyun/code/kiana/reference_project'

const WPS = [
  { id: 'WP01', slug: 'config-single-source', title: '配置单一真源：九层合并、Builtin 预填、类型化键全从合并结果读、settingsVersion 版本化迁移与回滚、$schema 发布', reports: ['00-config-design.md', '17-config.md'], refs: ['ClaudeCode/src/utils/settings', 'ClaudeCode/src/utils/config.ts', 'ClaudeCode/src/migrations', 'ClaudeCode/src/schemas', 'codex/codex-rs/config', 'codex/codex-rs/config-schema', 'codex/codex-rs/core (config loading)', 'gemini-cli/packages/cli/src/config (settings.ts, settingsSchema.ts, migration)', 'qwen-code/packages/cli/src/config'] },
  { id: 'WP02', slug: 'config-cli-profiles-env', title: 'CLI 配置覆盖 --settings/--config k=v/--config-json/--profile/--no-config、profiles.extends、env 注入、环境变量 A/B 类', reports: ['00-config-design.md', '17-config.md', '16-models-auth.md'], refs: ['ClaudeCode/src/utils/cliArgs.ts', 'ClaudeCode/src/utils/settings', 'ClaudeCode/src/utils/managedEnv.ts', 'ClaudeCode/src/utils/envValidation.ts', 'codex/codex-rs/cli', 'codex/codex-rs/config (profiles, -c overrides parsing)', 'codex/codex-rs/utils', 'gemini-cli/packages/cli/src/config'] },
  { id: 'WP03', slug: 'config-diagnostics-hotreload', title: '配置诊断与热加载：运行时 schema 校验、未知/弃用键告警、kiana config get/set/explain/validate、/config、原子写+指纹冲突、250ms 防抖热加载 ConfigChange、audit/config.jsonl、/doctor 层级视图', reports: ['00-config-design.md', '17-config.md', '20-ops.md'], refs: ['ClaudeCode/src/utils/settings', 'ClaudeCode/src/commands/config', 'ClaudeCode/src/tools/ConfigTool', 'ClaudeCode/src/commands/doctor', 'ClaudeCode/src/utils/doctorDiagnostic.ts', 'codex/codex-rs/file-watcher', 'codex/codex-rs/config', 'gemini-cli/packages/cli/src/config', 'opencode/packages/core', 'qwen-code/packages/cli'] },
  { id: 'WP04', slug: 'permission-rules', title: '统一权限规则解析：Claude 括号语法 Bash(git status:*)/Read(./src/**)/WebFetch(domain:x)、argv、路径 glob、非法规则 fail-closed 且可见；blockReads/denyInsteadOfPrompting 等边界键', reports: ['09-permissions.md', '00-config-design.md'], refs: ['ClaudeCode/src/utils/permissions/permissionRuleParser.ts', 'ClaudeCode/src/utils/permissions/permissions.ts', 'ClaudeCode/src/utils/permissions/filesystem.ts', 'ClaudeCode/src/utils/permissions/pathValidation.ts', 'ClaudeCode/src/utils/permissions/shadowedRuleDetection.ts', 'ClaudeCode/src/utils/permissions/permissionsLoader.ts', 'codex/codex-rs/execpolicy', 'codex/codex-rs/execpolicy-rules', 'gemini-cli/packages/core/src/policy', 'qwen-code/packages/core (permissions)', 'opencode/packages/core (permission)'] },
  { id: 'WP05', slug: 'shell-runtime', title: 'shell 运行时：默认 120s/最大 600s 超时、shell.* 命名空间（login、persistCwd、maxOutputChars、快照）、background 并发/保留期', reports: ['08-shell.md', '22-addendum.md'], refs: ['ClaudeCode/src/tools/BashTool', 'ClaudeCode/src/utils/Shell.ts', 'ClaudeCode/src/utils/ShellCommand.ts', 'ClaudeCode/src/utils/shell', 'ClaudeCode/src/utils/bash', 'ClaudeCode/src/utils/background', 'codex/codex-rs/shell-command', 'codex/codex-rs/core (exec, unified exec)', 'codex/codex-rs/exec-server', 'gemini-cli/packages/core/src/services/shellExecutionService.ts', 'opencode/packages/core (bash tool)'] },
  { id: 'WP06', slug: 'hooks', title: 'hooks 全链路：子代理经过统一 PreToolUse/PostToolUse、事件带 tool_use_id；扩展 if/once/asyncRewake/prompt handler、SubagentStart/Stop/Notification/PermissionRequest、hookTrust、/hooks', reports: ['13-hooks.md'], refs: ['ClaudeCode/src/utils/hooks', 'ClaudeCode/src/utils/hooks.ts', 'ClaudeCode/src/commands/hooks', 'codex/codex-rs/hooks', 'qwen-code/packages/core (hooks)', 'gemini-cli/packages/core/src/hooks', 'cline (hooks)'] },
  { id: 'WP07', slug: 'project-trust', title: '项目信任门：未受信仓库不加载 .kiana/agents、项目 hooks、项目 MCP、项目指令；首次进入仓库的信任提示与持久化；headless 行为', reports: ['14-skills-agents-plugins.md', '12-mcp.md', '01-memory.md', '13-hooks.md'], refs: ['ClaudeCode/src/utils/permissions/permissionSetup.ts', 'ClaudeCode/src/services/mcpServerApproval.tsx', 'ClaudeCode/src/utils/config.ts (trust dialog)', 'codex/codex-rs/core (trust / projects trust_level)', 'gemini-cli/packages/cli/src/config/trustedFolders.ts', 'qwen-code/packages/cli (trustedFolders)'] },
  { id: 'WP08', slug: 'sandbox', title: '沙箱：macOS Seatbelt 实装、Windows 明确不支持或接 windows-sandbox、sandbox.* 配置命名空间、--sandbox、/sandbox、降级事件、doctor 一致', reports: ['10-sandbox.md', '21-platform.md'], refs: ['ClaudeCode/src/utils/sandbox', 'ClaudeCode/src/commands/sandbox-toggle', 'codex/codex-rs/sandboxing (seatbelt .sbpl policy)', 'codex/codex-rs/linux-sandbox', 'codex/codex-rs/windows-sandbox-rs', 'codex/codex-rs/network-proxy', 'gemini-cli/packages/cli (sandbox-macos-*.sb)', 'qwen-code/packages/network-policy'] },
  { id: 'WP09', slug: 'plan-todo-ask', title: 'plan 模式闭环：PlanState、update_plan/TodoWrite 原生工具、/plan、--plan、Shift+Tab、只读门禁、ExitPlanMode 审批、todo 面板；AskUserQuestion 工具接 TUI AskUserDialog', reports: ['15-planning.md', '04-tui-input.md'], refs: ['ClaudeCode/src/tools/EnterPlanModeTool', 'ClaudeCode/src/tools/ExitPlanModeTool', 'ClaudeCode/src/tools/TodoWriteTool', 'ClaudeCode/src/tools/AskUserQuestionTool', 'ClaudeCode/src/tools/VerifyPlanExecutionTool', 'ClaudeCode/src/utils/planModeV2.ts', 'ClaudeCode/src/utils/plans.ts', 'ClaudeCode/src/commands/plan', 'codex/codex-rs/core (update_plan tool / plan handler)', 'codex/codex-rs/collaboration-mode-templates', 'codex/codex-rs/user-input', 'gemini-cli/packages/core (plan mode, ask_user / write_todos)', 'qwen-code/packages/core (todoWrite, exitPlanMode)', 'cline (plan/act)'] },
  { id: 'WP10', slug: 'project-instructions', title: '项目指令：大小上限与截断诊断、内容转义、@import（环检测、深度）、子目录按需加载、--add-dir 指令、exclude、子代理继承、/init、/context all', reports: ['01-memory.md', '02-context.md'], refs: ['ClaudeCode/src/utils/claudemd.ts', 'ClaudeCode/src/utils/markdownConfigLoader.ts', 'ClaudeCode/src/commands/init.ts', 'ClaudeCode/src/commands/context', 'codex/codex-rs/core (project_doc / AGENTS.md)', 'gemini-cli/packages/core/src/utils/memoryImportProcessor.ts', 'gemini-cli/packages/core/src/utils/memoryDiscovery.ts', 'qwen-code/packages/core (memory discovery)', 'opencode (instructions)'] },
  { id: 'WP11', slug: 'memory', title: '记忆可用：自动提取走 TrustedGate/autoApproveSources、memory 配置块、AllowAlways 生效、/memory 与 kiana memory list|show|edit|rebuild|audit、/reload 刷新、headless 行为、死代码清理', reports: ['01-memory.md'], refs: ['ClaudeCode/src/memdir', 'ClaudeCode/src/services/extractMemories', 'ClaudeCode/src/services/SessionMemory', 'ClaudeCode/src/services/autoDream', 'ClaudeCode/src/utils/memory', 'ClaudeCode/src/commands/memory', 'codex/codex-rs/memories', 'gemini-cli/packages/core/src/tools/memoryTool.ts', 'qwen-code/packages/core (memory)', 'kilocode (memory)', 'letta', 'mem0'] },
  { id: 'WP12', slug: 'work-multiagent', title: 'Work/多代理默认可用：task 默认激活或首启引导、Work 审批 TUI（选项与收据）、WorkEventSink 生产投影、子代理控制面 send/wait/interrupt/resume、agent frontmatter 全字段、/agents、--agents', reports: ['14-skills-agents-plugins.md', '15-planning.md', '21-platform.md'], refs: ['ClaudeCode/src/tools/AgentTool', 'ClaudeCode/src/tools/SendMessageTool', 'ClaudeCode/src/tools/TaskCreateTool', 'ClaudeCode/src/tools/TaskListTool', 'ClaudeCode/src/tools/TaskStopTool', 'ClaudeCode/src/tools/TeamCreateTool', 'ClaudeCode/src/coordinator', 'ClaudeCode/src/commands/agents', 'ClaudeCode/src/utils/forkedAgent.ts', 'codex/codex-rs/core (agent tools: spawn_agent/send_input/wait)', 'codex/codex-rs/agent-roles', 'codex/codex-rs/message-board', 'qwen-code/packages/core (subagents, agent teams)', 'opencode (agent / task tool)', 'kilocode (agent manager)'] },
  { id: 'WP13', slug: 'headless-sdk', title: 'headless/SDK 契约：--output-format text|json|stream-json、固定键序 result 对象、--input-format stream-json、稳定退出码、--json-schema 结构化输出、--permission-prompt-tool、budget/loopGuard、kiana-sdk', reports: ['18-headless-sdk.md'], refs: ['ClaudeCode/src/entrypoints', 'ClaudeCode/src/cli', 'ClaudeCode/src/QueryEngine.ts', 'ClaudeCode/src/utils/permissions/PermissionPromptToolResultSchema.ts', 'ClaudeCode/src/utils/sdkEventQueue.ts', 'ClaudeCode/src/tools/SyntheticOutputTool', 'codex/codex-rs/exec (exec --json, output-schema)', 'codex/sdk', 'gemini-cli/packages/cli (nonInteractive, output json)', 'qwen-code/packages/sdk-typescript', 'opencode/packages/sdk'] },
  { id: 'WP14', slug: 'sessions-checkpoint', title: '会话：检查点默认开、/rewind /undo、会话 GC/retention、kiana sessions list|doctor|repair、/side', reports: ['03-sessions.md'], refs: ['ClaudeCode/src/utils/fileHistory.ts', 'ClaudeCode/src/commands/rewind', 'ClaudeCode/src/utils/sessionStorage.ts', 'ClaudeCode/src/utils/sessionRestore.ts', 'ClaudeCode/src/utils/listSessionsImpl.ts', 'ClaudeCode/src/utils/sideQuestion.ts', 'ClaudeCode/src/commands/resume', 'codex/codex-rs/rollout', 'codex/codex-rs/thread-store', 'gemini-cli/packages/core (checkpointing, GitService shadow repo)', 'aider (/undo)', 'cline (checkpoints)'] },
  { id: 'WP15', slug: 'commands-tui', title: '命令表面与 TUI 精修：/help /init /review /usage /cost /status /context /doctor /autocompact /agents /skills /hooks /mcp；队列编辑、粘贴折叠、图片、diff 渲染、主题、statusline', reports: ['06-commands.md', '04-tui-input.md', '05-tui-render.md'], refs: ['ClaudeCode/src/commands (help, init, review, usage, cost, status, context, doctor, agents, skills, hooks, mcp, statusline)', 'ClaudeCode/src/components', 'ClaudeCode/src/utils/pasteStore.ts', 'ClaudeCode/src/utils/imagePaste.ts', 'ClaudeCode/src/utils/messageQueueManager.ts', 'codex/codex-rs/tui', 'gemini-cli/packages/cli/src/ui/commands', 'qwen-code/packages/cli/src/ui', 'opencode/packages/tui'] },
  { id: 'WP16', slug: 'tools-web-media', title: '工具面：Read 图片/PDF/notebook、NotebookEdit、LSP 工具、Glob/LS 语义、apply_patch 门槛、原生 WebFetch/WebSearch（域规则、缓存、代理、内容提取）', reports: ['07-file-tools.md', '11-web-media.md'], refs: ['ClaudeCode/src/tools/FileReadTool', 'ClaudeCode/src/tools/NotebookEditTool', 'ClaudeCode/src/tools/LSPTool', 'ClaudeCode/src/tools/GlobTool', 'ClaudeCode/src/tools/GrepTool', 'ClaudeCode/src/tools/WebFetchTool', 'ClaudeCode/src/tools/WebSearchTool', 'ClaudeCode/src/utils/pdf.ts', 'ClaudeCode/src/utils/notebook.ts', 'ClaudeCode/src/services/lsp', 'codex/codex-rs/apply-patch', 'codex/codex-rs/file-search', 'opencode/packages/core (lsp, webfetch)', 'gemini-cli/packages/core/src/tools (web-fetch.ts, web-search.ts, read-many-files)', 'qwen-code/packages/core/src/tools'] },
  { id: 'WP17', slug: 'mcp-governance', title: 'MCP 治理：mcp.local.json 作用域、项目 server 批准 UI、凭据脱敏、server instructions、allowedMcpServers/denied、OAuth', reports: ['12-mcp.md'], refs: ['ClaudeCode/src/services/mcp', 'ClaudeCode/src/utils/mcp', 'ClaudeCode/src/services/mcpServerApproval.tsx', 'ClaudeCode/src/tools/McpAuthTool', 'ClaudeCode/src/commands/mcp', 'codex/codex-rs/rmcp-client', 'codex/codex-rs/codex-mcp', 'gemini-cli/packages/core/src/mcp', 'opencode (mcp)', 'qwen-code/packages/core (mcp)'] },
  { id: 'WP18', slug: 'models-auth', title: '模型与认证：keyring 凭据后端、fallbackModels、fastMode、CA/mTLS、textVerbosity、alwaysThinking、登录流程', reports: ['16-models-auth.md'], refs: ['ClaudeCode/src/utils/secureStorage', 'ClaudeCode/src/utils/auth.ts', 'ClaudeCode/src/utils/model', 'ClaudeCode/src/utils/fastMode.ts', 'ClaudeCode/src/utils/mtls.ts', 'ClaudeCode/src/utils/caCerts.ts', 'ClaudeCode/src/services/oauth', 'ClaudeCode/src/commands/login', 'codex/codex-rs/keyring-store', 'codex/codex-rs/login', 'codex/codex-rs/model-provider', 'codex/codex-rs/secrets', 'opencode/packages/core (auth, provider)'] },
  { id: 'WP19', slug: 'ops-telemetry', title: '运维：OTel 全信号导出、statusLine、更新检查、/usage /cost /stats /status、分发安装与 release-notes', reports: ['20-ops.md'], refs: ['ClaudeCode/src/services/analytics', 'ClaudeCode/src/commands/statusline.tsx', 'ClaudeCode/src/utils/autoUpdater.ts', 'ClaudeCode/src/utils/releaseNotes.ts', 'ClaudeCode/src/cost-tracker.ts', 'ClaudeCode/src/commands/stats', 'ClaudeCode/src/commands/usage', 'codex/codex-rs/otel', 'codex/codex-rs/statsig', 'codex/codex-rs/install-context', 'gemini-cli/packages/core/src/telemetry'] },
  { id: 'WP20', slug: 'integrations', title: 'IDE/Git/review 集成：/ide /review /commit /pr /worktree、ide_diagnostics、git_status/diff 工具、/security-review', reports: ['19-integrations.md'], refs: ['ClaudeCode/src/commands/review.ts', 'ClaudeCode/src/commands/commit.ts', 'ClaudeCode/src/commands/commit-push-pr.ts', 'ClaudeCode/src/commands/security-review.ts', 'ClaudeCode/src/commands/ide', 'ClaudeCode/src/utils/ide.ts', 'ClaudeCode/src/tools/EnterWorktreeTool', 'ClaudeCode/src/utils/git', 'codex/codex-rs/git-utils', 'codex/codex-rs/worktree', 'gemini-cli/packages/vscode-ide-companion', 'qwen-code/packages/vscode-ide-companion', 'aider'] },
  { id: 'WP21', slug: 'control-plane-protocol', title: '控制面协议：kiana-host sidecar、stdio JSONL 协议 v1（hello、sessions.*、work.*、config.*、auth.*、respond_ui、permission_card、seq/replay）、daemon 可写路由、本地 Web 安全（一次性 token→cookie、拒绝通配地址）、协议 schema 进 CI', reports: ['24-desktop-gui.md', '23-other-references.md', '18-headless-sdk.md'], refs: ['ClaudeCode/src/server', 'ClaudeCode/src/bridge', 'ClaudeCode/src/remote', 'codex/codex-rs/app-server-protocol', 'codex/codex-rs/app-server', 'codex/codex-rs/app-server-transport', 'codex/codex-rs/websocket-auth', 'opencode/packages/server', 'opencode/packages/protocol', 'goose (goose-acp)'] },
  { id: 'WP22', slug: 'desktop-mvp', title: '桌面端 Tauri 2 MVP：工作区选择、会话侧栏、流式对话、工具卡片、内联审批、停止、模型/思考/权限设置、只读 Work 视图；sidecar 生命周期；macOS arm64/Windows x64/Ubuntu deb 打包', reports: ['24-desktop-gui.md'], refs: ['ClaudeCode/src/commands/desktop', 'ClaudeCode/src/utils/claudeDesktop.ts', 'qwen-code/packages/desktop/src-tauri（Tauri 2.8.5，Apache-2.0，可直接抄壳）', 'qwen-code/packages/web-shell', 'opencode/packages/desktop（Electron，只抄 UI/交互）', 'opencode/packages/session-ui', 'opencode/packages/ui', 'goose/ui/desktop'] },
  { id: 'WP23', slug: 'desktop-v1', title: '桌面端 v1：Work 写操作、diff 与回滚、文件树、CodeMirror、PTY 终端、MCP/扩展/记忆设置页、协议 v2 seq/replay、自动更新与签名', reports: ['24-desktop-gui.md'], refs: ['ClaudeCode/src/server', 'ClaudeCode/src/components', 'qwen-code/packages/desktop', 'opencode/packages/desktop', 'opencode/packages/session-ui', 'goose/ui/desktop'] },
  { id: 'WP24', slug: 'work-productization', title: '差异化 Work 产品化：/work 面板、kiana work list/show --json、验收门与审计导出（批准/收据/证据）、worktree/CoW 隔离 --worktree、企业 managed-settings.d/MDM、CI 门禁示例', reports: ['00-overview.md', '21-platform.md', '14-skills-agents-plugins.md'], refs: ['ClaudeCode/src/tools/EnterWorktreeTool', 'ClaudeCode/src/tools/ExitWorktreeTool', 'ClaudeCode/src/utils/getWorktreePaths.ts', 'ClaudeCode/src/utils/settings/mdm', 'ClaudeCode/src/services/remoteManagedSettings', 'ClaudeCode/src/services/policyLimits', 'codex/codex-rs/worktree', 'kilocode (agent manager worktree)', 'qwen-code (agent teams worktree)', 'codex/codex-rs/cloud-config'] },
]

const COMMON = `
你在为 Kiana（/home/ctyun/code/kiana，Rust workspace，许可 MIT）写实施方案的一个工作包。方案的读者是执行代码的 codex（gpt-6.2-sol），它会按你的方案直接照抄参考项目的源码再改造。
用户的要求原话："我想要一个完整方案，重点是验收条件，中间怎么干可以直接让codex做的时候直接找能抄的去抄就行"。所以：验收条件是重点，必须可执行、可判定；实现路径以"抄哪里"为主，不要写长篇设计。

资料：
- 功能差距审计：${FG}/ 下的分节报告（已有现状证据与提案），总览 ${FG}/00-overview.md，配置总设计 ${FG}/00-config-design.md。
- 参考源码：${REF}/（浅克隆）。各项目许可：codex、gemini-cli、qwen-code、goose、cline、aider、letta、mem0 为 Apache-2.0；opencode、kilocode、oh-my-pi 为 MIT。
- 抄写规则：所有参考项目（含 ${REF}/ClaudeCode、restate 等）都可以直接抄，用户已明确不做许可筛选。能抄就抄，优先选与 Kiana 形态最接近的实现（Rust 优先于 TS）。凡是对齐 Claude Code 语义的功能（权限规则语法、hooks、plan 模式、记忆、AskUserQuestion、settings 层级、slash 命令等），${REF}/ClaudeCode/src 是首选来源，要逐文件看；codex-rs 是 Rust 结构首选来源。在"可抄来源"表里如实记下来源项目和其 LICENSE 文件写的许可（没有 LICENSE 就写"无"），仅作记录，不影响是否采用。
- Kiana 硬约束（来自仓库 CLAUDE.md，你已经看得到）：落盘/协议/模型 JSON 走 kiana-json；单线程 LocalSet、!Send 设计；取消用 CancellationToken；依赖版本精确 pin、不升级，新增依赖要登记 ARCHITECTURE.md 附录 A，优先复用 workspace 里已有的依赖（查 /home/ctyun/code/kiana/Cargo.toml）；已落盘数据格式变化须版本化迁移可回滚；测试用 cargo nextest run -p <crate>，快照用 insta。
- 不要修改 /home/ctyun/code/kiana 仓库与 reference_project 里的任何文件。只允许写 ${OUT}/ 下你负责的那个文件。

工作要求：
1. 先读对应审计报告，再到 Kiana 代码里确认现状（每条现状给 crates/...:行号，必须是你亲自 sed/grep 过的）。agent_session 已拆成目录 crates/kiana-session/src/agent_session/，报告里旧的 agent_session.rs 行号可能过时，以当前代码为准。
2. 在参考源码里找到能抄的实现：精确到文件路径（相对 ${REF}）和行号区间或符号名，说明它实现了哪块、许可、要怎么改造成 Kiana 的形态（例如 TS→Rust、换成 kiana-json、接 LocalSet）。每个源都必须亲自打开确认存在。找不到可抄的就写"无可抄源，自写"并说明参照的行为。
3. 写验收条件（重点）：每条编号 <WPID>-AC<nn>，格式：
   - 场景（Given/When/Then 或输入→期望输出）
   - 验证方式：具体命令（如 cargo nextest run -p kiana-config -E 'test(settings_local_overrides_theme)'）、要新增的测试文件路径与测试名、golden/insta 快照名、或手工 tmux/e2e 脚本步骤
   - 通过判据：可机读的判定（退出码、快照字节一致、JSON 字段值、日志行）
   - 必须包含负面用例（非法输入、未授权、超时、崩溃恢复、旧数据迁移/回滚）与兼容性用例（旧配置/旧会话文件仍可读）
   - 每个工作包整体还要有一个"完成定义"（DoD）：全部 AC 通过 + 指定 crate 测试零失败 + cargo clippy 无新增告警 + 文档更新位置。
4. 把工作包切成 codex 可单独执行的任务切片（每片 ≤ 2 天），每片给：目标、抄写来源（路径:行号）、改动落点（Kiana 文件）、本片对应哪些 AC、前置切片。
5. 列出依赖的其他工作包（用 WP 编号：WP01 配置真源，WP02 CLI/profiles，WP03 配置诊断热加载，WP04 权限规则，WP05 shell，WP06 hooks，WP07 信任门，WP08 沙箱，WP09 plan/todo/ask，WP10 项目指令，WP11 记忆，WP12 Work/多代理，WP13 headless/SDK，WP14 会话检查点，WP15 命令与TUI，WP16 工具与web，WP17 MCP，WP18 模型认证，WP19 运维，WP20 集成，WP21 控制面协议，WP22 桌面MVP，WP23 桌面v1，WP24 Work 产品化）以及需要用户拍板的开放问题。

输出文件用简体中文，Markdown，结构固定：
# <WPID> <标题>
## 目标与范围（含明确不做的内容）
## 现状（证据）
## 可抄来源（表格：来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点）
## 验收条件
## 任务切片
## 依赖与开放问题
`

const DRAFT_SCHEMA = {
  type: 'object',
  properties: {
    id: { type: 'string' },
    file: { type: 'string' },
    ac_count: { type: 'integer' },
    slice_count: { type: 'integer' },
    copy_sources: { type: 'array', items: { type: 'object', properties: { path: { type: 'string' }, license: { type: 'string' }, what: { type: 'string' } }, required: ['path', 'license', 'what'] } },
    depends_on: { type: 'array', items: { type: 'string' } },
    open_questions: { type: 'array', items: { type: 'string' } },
  },
  required: ['id', 'file', 'ac_count', 'slice_count', 'copy_sources', 'depends_on', 'open_questions'],
}

const VERIFY_SCHEMA = {
  type: 'object',
  properties: {
    id: { type: 'string' },
    issues_found: { type: 'integer' },
    fixed: { type: 'array', items: { type: 'string' } },
    remaining: { type: 'array', items: { type: 'string' } },
    ac_count_after: { type: 'integer' },
  },
  required: ['id', 'issues_found', 'fixed', 'remaining', 'ac_count_after'],
}

phase('Draft')
const results = await pipeline(
  WPS,
  wp => agent(
    `${COMMON}\n\n你负责的工作包：${wp.id} ${wp.title}\n主要审计报告：${wp.reports.map(r => FG + '/' + r).join('、')}\n建议优先查看的参考源（不限于此，自己再 grep）：${wp.refs.join('；')}\n输出文件：${OUT}/${wp.id}-${wp.slug}.md\n写完后返回结构化摘要。`,
    { label: `draft:${wp.id}`, phase: 'Draft', schema: DRAFT_SCHEMA, model: M, effort: 'high' }
  ),
  (draft, wp) => agent(
    `你是对抗性审核者，审核并就地修正 ${OUT}/${wp.id}-${wp.slug}.md（Kiana 实施方案工作包：${wp.title}）。默认怀疑一切，逐条核实：
1. "现状"里每个 Kiana 路径:行号：在 /home/ctyun/code/kiana 里 sed -n 打开，内容不符就改成正确行号或删除该断言。
2. "可抄来源"每一行：在 ${REF} 下确认路径存在、行号区间指向所说的实现，不符就修正或换成更好的来源。不做许可筛选（用户已明确所有参考项目都能抄，含 ClaudeCode），不要因为许可删除来源。如果有更贴近 Kiana 的可抄实现（例如 Rust 版本）没被列出，补上。
3. 验收条件：每条必须有具体验证命令或测试路径/测试名、可机读通过判据；含糊的（"体验良好""正确处理"）改写成可判定的。检查是否缺负面用例（非法输入、权限拒绝、超时、崩溃/kill -9 恢复、旧数据迁移与回滚、headless 无 UI 路径），缺就补。验证命令要符合仓库约定（cargo nextest run -p <crate>，insta 快照，禁止 cargo fmt 改文件）。
4. 任务切片：每片都要有抄写来源或明确"自写"、落点文件、对应 AC 编号；AC 没有被任何切片覆盖的要补切片或补映射。
5. 检查是否违反 Kiana 约束：JSON 没走 kiana-json、引入多线程/Send 改造、升级依赖、落盘格式变化没迁移。
不要修改仓库与 reference_project，只改这个方案文件。草稿作者的摘要：${JSON.stringify(draft)}`,
    { label: `verify:${wp.id}`, phase: 'Verify', schema: VERIFY_SCHEMA, model: M, effort: 'high' }
  ).then(v => ({ wp: wp.id, file: `${OUT}/${wp.id}-${wp.slug}.md`, draft, verify: v }))
)

const ok = results.filter(Boolean)
log(`完成 ${ok.length}/${WPS.length} 个工作包`)
const missing = WPS.filter(w => !ok.find(r => r.wp === w.id)).map(w => w.id)
if (missing.length) log(`缺失工作包：${missing.join(', ')}`)

phase('Synthesize')
const fileList = ok.map(r => r.file).join('\n')
const master = await agent(
  `你在汇总 Kiana 的完整实施方案。读这些工作包文件（每个都已写好验收条件、可抄来源、任务切片）：\n${fileList}\n以及 ${FG}/00-overview.md（原 P0/P1/P2 47 项与 8 步顺序）、${FG}/24-desktop-gui.md。
写 ${OUT}/00-MASTER-PLAN.md（简体中文），内容：
1. 一页纸摘要：目标、里程碑、总工期估计（按 codex 执行 + 人工核对）。
2. 依赖图：工作包之间的 DAG（Mermaid 或 ASCII），标出关键路径与可并行轨道（桌面轨 WP21→WP22→WP23 与核心轨的交汇点）。
3. 里程碑 M0..M6，每个里程碑列出包含的工作包与"里程碑验收门"：端到端可演示场景（逐步操作 + 期望结果 + 判定命令），例如 M1 "settings.local.json 设 theme 生效且 kiana config explain 显示来源"。里程碑门禁必须引用各 WP 的 AC 编号。
4. 全局完成定义：每个切片交付时 codex 必须满足的检查（cargo check -p、nextest、clippy、fmt --check、git diff --check、文档）以及我（Claude）核对时的抽查方法。
5. 抄写规则：所有参考项目都可抄（用户决定不做许可筛选）；各项目源码入口速查表；TS→Rust 翻译要点。
6. codex 任务模板：一个可复制的派工提示词模板（目标、抄写来源、落点、AC、禁止事项、汇报格式）。
7. 风险与开放问题汇总（从各 WP 合并去重，标出需要用户拍板的）。
8. 工作包索引表：WP | 标题 | AC 数 | 切片数 | 依赖 | 主要抄写来源 | 文件。
各工作包摘要（含核查结果）：${JSON.stringify(ok.map(r => ({ wp: r.wp, ac: r.verify ? r.verify.ac_count_after : r.draft.ac_count, slices: r.draft.slice_count, deps: r.draft.depends_on, sources: r.draft.copy_sources.map(s => s.path + ' [' + s.license + ']'), open: r.draft.open_questions, remaining: r.verify ? r.verify.remaining : [] })))}
只写 ${OUT}/00-MASTER-PLAN.md，不要改其他文件。返回该文件的要点摘要（不超过 40 行）。`,
  { label: 'synthesize', phase: 'Synthesize', model: M, effort: 'high' }
)

const critic = await agent(
  `你是完整性审查者。对照 ${FG}/00-overview.md 的 P0（11 项）、P1（21 项）、P2（15 项）与 8 步顺序、${FG}/01-memory.md 的记忆缺陷清单、${FG}/00-config-design.md 的 15 个配置问题、${FG}/24-desktop-gui.md 的 MVP 8 条验收，检查 ${OUT}/ 下的 00-MASTER-PLAN.md 与 WP*.md 是否全部覆盖。
写 ${OUT}/01-COVERAGE.md：表格逐项列出 原条目 | 覆盖的 WP 与 AC 编号 | 状态（覆盖/部分/缺失）。对"部分/缺失"的条目，直接在对应 WP 文件补上验收条件（编号续接）或在 00-MASTER-PLAN.md 的"明确不做"里注明理由。同时抽查 10 个 WP 文件里的"可抄来源"路径在 ${REF} 下确实存在，结果写进 01-COVERAGE.md 末尾。不要改仓库代码。返回：覆盖统计与你补了哪些条目。`,
  { label: 'coverage-critic', phase: 'Synthesize', model: M, effort: 'high' }
)

return { workpackages: ok.map(r => ({ wp: r.wp, file: r.file, ac: r.verify ? r.verify.ac_count_after : r.draft.ac_count, slices: r.draft.slice_count, issues: r.verify ? r.verify.issues_found : null, remaining: r.verify ? r.verify.remaining : null })), missing, master, critic }
