export const meta = {
  name: 'kiana-feature-gap-detailed',
  description: '按 20 个细分子系统逐项对照 Claude Code 与 Codex CLI，核实 Kiana 现状并写出功能清单与配置设计',
  phases: [
    { title: 'Map', detail: '每个子系统逐项盘点 Kiana 现状' },
    { title: 'Verify', detail: '对"缺失/部分"逐条找反证' },
    { title: 'Section', detail: '每个子系统写一节详细清单' },
    { title: 'Completeness', detail: '查漏：参照功能有没有被漏掉' },
    { title: 'Synthesize', detail: '总路线图与统一配置设计' },
  ],
}

const OUT = '/tmp/kplan/feature-gap'
const COMMON = `仓库：/home/ctyun/code/kiana（Rust workspace，32 个 crate。Kiana 是 Work/Agent/Run/Context/Event 五抽象的编码 agent 平台，移植自 TS 的 pi，现在要做成完全自有的产品，目标是达到 Claude Code 与 Codex CLI 的完成度）。
规则：
- 对仓库严格只读：不修改仓库任何文件，不运行 cargo / rustfmt / 构建 / 测试（另有任务正在构建并修改 crates/kiana-session/src/agent_session/，那里的文件可读）。用 grep / rg / find / sed -n 读代码。文件很大，按需读片段。
- 以代码为准，docs/ 只作线索（docs/history/ 是历史资料）。"complete" 指有用户入口且有调用链接通；只有类型、TODO、测试替身算 stub；接通了但缺关键子能力算 partial。
- 每条结论写证据：文件路径 + 符号名或行号。
- 关于 Claude Code / Codex 的功能描述，如果你不确定，可以用 WebFetch / WebSearch 查官方文档（Claude Code：https://docs.claude.com/en/docs/claude-code/ 下各页；Codex：https://developers.openai.com/codex/ 与 https://github.com/openai/codex/tree/main/docs）。请求里不要带任何仓库、用户或项目信息。查不到就标"参照细节待确认"，不要编造。`

const DIMS = [
  { key: '01-memory', title: '记忆与项目指令', scope: 'crates/kiana-memory、kiana-resources、kiana-session（system prompt 组装、记忆工具）、kiana-config。', checklist: `Claude Code：CLAUDE.md 层级（企业托管策略路径 / 用户 ~/.claude/CLAUDE.md / 项目 ./CLAUDE.md 或 .claude/CLAUDE.md / 已废弃的 CLAUDE.local.md）；从 cwd 向上递归加载，子目录 CLAUDE.md 在读到该目录文件时按需加载；@path 导入（最大深度、相对/家目录路径、代码块内不展开）；# 快捷写入记忆；/memory 打开编辑；/init 生成；自动记忆（按项目的 memory 目录、MEMORY.md 索引、类型 user/feedback/project/reference、召回进上下文、更新与删除过期记忆）；记忆的大小限制与截断。Codex：AGENTS.md（~/.codex/AGENTS.md 全局，仓库根到 cwd 每层合并，AGENTS.override.md，project_doc_max_bytes，project_doc_fallback_filenames）；experimental memories。通用要点：记忆作用域（全局/项目/会话/团队共享）、写入方式（工具、命令、自动提取）、检索方式（全量注入还是按相关性召回、向量/关键词）、过期与冲突处理、隐私与可见性、记忆与压缩的关系（压缩后是否重新注入）、多 agent 间共享记忆、记忆文件格式与可编辑性、审计。` },
  { key: '02-context', title: '上下文窗口管理与压缩', scope: 'crates/kiana-compaction、kiana-session（compaction.rs、request.rs）、kiana-agent-core、kiana-ai（token 计数、缓存）。', checklist: `自动压缩触发阈值与可配置；手动 /compact 带自定义指令；压缩摘要的结构与保留内容（文件、待办、决策）；压缩失败回退；工具结果清理 / 微压缩（旧工具输出折叠）；大文件、大工具输出截断与分页；/context 可视化上下文占用（system、工具、记忆、消息分项）；token 实时计数与剩余百分比显示；prompt caching（cache_control 断点、缓存命中统计）；长上下文模型（1M）支持；图片在上下文中的处理；压缩前 hook（PreCompact）；Codex 的 auto compact token limit 与 /compact。` },
  { key: '03-sessions', title: '会话持久化、恢复与回退', scope: 'crates/kiana-session-core、kiana-session（session manager、navigation、树）、kiana-durable、kiana-export。', checklist: `会话文件格式与位置（Claude Code 的项目目录 jsonl、Codex 的 rollout 文件）；--continue 继续最近会话、--resume 选择器（按项目过滤、搜索、预览）；会话命名/重命名；fork 会话；树状分支导航（Esc Esc 回到之前的消息编辑重发）；checkpoint：每次编辑前快照，/rewind 可选回退代码、对话或两者；Codex undo；导出（markdown、html、json）与分享；会话清理与保留期限（cleanupPeriodDays）；跨设备/云端会话；崩溃恢复（中途退出后能否接着跑）；会话内搜索；多会话并行。` },
  { key: '04-tui-input', title: 'TUI 输入与交互', scope: 'crates/kiana-tui、kiana-interactive、kiana-ui-kit、kiana-chord。', checklist: `多行输入（Shift+Enter、反斜杠续行）；粘贴大段文本折叠显示；图片粘贴与拖拽；@ 文件/目录引用与模糊补全；! 直接执行 shell；# 写入记忆；/ 命令补全；历史记录与 Ctrl+R 搜索；vim 编辑模式；快捷键自定义（keybindings.json、chord）；运行中插入消息（排队 / 打断后注入）；Esc 中断、Esc Esc 回退；Ctrl+O 详细 transcript 模式；Shift+Tab 切换权限模式；外部编辑器编辑长提示（Ctrl+G）；复制输出；鼠标支持；终端兼容性（tmux、Windows Terminal、SSH）；屏幕阅读器/无障碍。` },
  { key: '05-tui-render', title: 'TUI 渲染与界面反馈', scope: 'crates/kiana-tui、kiana-ui-kit、kiana-theme、kiana-interactive。', checklist: `Markdown 渲染、代码高亮；流式输出；思考过程显示/折叠；工具调用卡片（参数、结果摘要、可展开）；文件编辑 diff 展示（行内/并排、语法高亮）；审批对话框（一次/本会话/永久允许、编辑后执行、拒绝并说明原因）；进度与 spinner、耗时与 token 显示；状态栏（statusline 自定义脚本）；主题（亮/暗/自定义、色盲友好）；output styles（解释型、学习型等可切换的回答风格）；通知（终端响铃、系统通知、任务完成提醒）；todo 列表面板；后台任务面板；subagent 运行展示；错误展示与重试提示；宽度自适应与长输出折叠。` },
  { key: '06-commands', title: '斜杠命令与自定义命令', scope: 'crates/kiana-interactive、kiana-tui、kiana-resources、kiana-extensions、kiana-session（commands.rs）。', checklist: `内置命令全集对照（Claude Code：/help /clear /compact /config /context /cost /doctor /init /login /logout /mcp /memory /model /permissions /resume /rewind /review /status /statusline /agents /hooks /add-dir /export /bashes /todos /vim /terminal-setup /bug /release-notes /usage 等；Codex：/model /approvals /new /init /compact /diff /mention /status /mcp /review /undo /quit 等）；自定义命令文件（.claude/commands/*.md、~/.claude/commands、命名空间子目录、$ARGUMENTS 与 $1 位置参数、frontmatter：description、allowed-tools、model、argument-hint、!bash 预执行、@文件引用）；Codex 自定义 prompts（~/.codex/prompts）；MCP prompts 作为命令；插件提供的命令；命令补全与帮助。逐条列出 Kiana 现有的所有内置命令（名字和作用），找出缺哪些。` },
  { key: '07-file-tools', title: '文件读写、编辑与代码搜索工具', scope: 'crates/kiana-tools、kiana-session（builtin_tools.rs、tool_registry.rs）、kiana-codemode。', checklist: `Read（行范围、长行截断、图片、PDF 分页、Jupyter notebook）；Write；Edit（精确替换、replace_all、唯一性校验、先读后写约束、外部修改检测）；MultiEdit；apply_patch（Codex 格式，增删改移文件）；NotebookEdit；Glob（按修改时间排序）；Grep（ripgrep、输出模式、上下文行、多行、类型过滤）；LS；LSP 工具（定义、引用、诊断）；编辑后自动诊断/格式化反馈；文件编码与换行保持；二进制文件处理；.gitignore 尊重；大仓库性能。逐条列出 Kiana 现有工具名与参数。` },
  { key: '08-shell', title: 'Shell 执行与后台任务', scope: 'crates/kiana-tools、kiana-sandbox、kiana-session（bash 相关）、kiana-env。', checklist: `Bash 工具（超时、最大输出、截断策略、工作目录持久化、环境变量持久化、login shell / 用户 shell 配置）；后台运行（run_in_background、输出查询、终止、列表 /bashes）；Monitor 式流式监控；交互式命令处理（PTY、stdin）；Codex unified exec / PTY 会话；shell 环境变量策略（Codex shell_environment_policy：inherit/include/exclude/set）；命令前缀/危险命令识别；长时间运行进程管理（dev server）；Windows PowerShell 支持；命令执行结果的结构化（exit code、stderr）。` },
  { key: '09-permissions', title: '权限与审批', scope: 'crates/kiana-permissions、kiana-session（approval.rs、tool_policy.rs）、kiana-config、kiana-interactive。', checklist: `Claude Code 权限模式（default / acceptEdits / plan / bypassPermissions）与切换；规则语法（Bash(npm run test:*)、Read(./secrets/**)、Edit(...)、WebFetch(domain:x)、mcp__server__tool）；allow / ask / deny 优先级；规则来源分层（托管、项目、用户、会话）；additionalDirectories / /add-dir；审批选项（仅此次、本会话、永久写入规则）；拒绝时反馈原因给模型；受信任目录首次确认；企业托管强制策略（disableBypassPermissionsMode）。Codex：approval_policy（untrusted / on-failure / on-request / never）；execpolicy 规则文件（prefix_rule、匹配与决策）；--full-auto、--yolo；trusted projects。权限审计日志。` },
  { key: '10-sandbox', title: '沙箱与网络控制', scope: 'crates/kiana-sandbox、kiana-env、kiana-permissions，docs/SANDBOX.md。', checklist: `OS 级沙箱：Linux（bubblewrap、landlock、seccomp）、macOS（seatbelt）、Windows；Codex sandbox_mode（read-only / workspace-write / danger-full-access）与 writable_roots、network_access；Claude Code sandbox 设置（文件系统与网络隔离、允许域名、代理、excludedCommands、沙箱失败时降级询问）；网络出站白名单/代理；容器/devcontainer 支持；沙箱不可用时的行为与提示；沙箱对 MCP、hooks 的作用范围；/sandbox 调试命令。` },
  { key: '11-web-media', title: 'Web 与多模态', scope: 'crates/kiana-tools、kiana-ai、kiana-tui、kiana-builtin-extensions。', checklist: `WebFetch（HTML 转 markdown、域名权限、缓存、重定向处理、用小模型提炼）；WebSearch（provider、域名过滤、引用来源）；图片输入（粘贴、文件路径、截图、--image 参数）；PDF 读取；模型输出图片/图表；浏览器自动化（MCP 或内置）；音频；Codex web_search 开关。` },
  { key: '12-mcp', title: 'MCP', scope: 'crates/kiana-mcp、kiana-config、kiana-session（tool_registry、tool_loadout）。', checklist: `客户端传输：stdio、streamable HTTP、SSE、WebSocket；OAuth 2.1 认证与令牌存储、headers、环境变量展开；配置作用域（Claude Code：local / project .mcp.json / user；Codex：config.toml [mcp_servers]）；项目级服务器首次使用需批准；claude mcp add/list/remove/get 管理命令、/mcp 面板（状态、重连、认证）；工具 / resources（@ 引用）/ prompts（斜杠命令）支持；list_changed 动态更新；elicitation；工具输出大小限制与截断；启动超时、工具超时；工具搜索/延迟加载（大量工具时）；作为 MCP server 运行（codex mcp-server、claude mcp serve）；企业白名单/黑名单。` },
  { key: '13-hooks', title: 'Hooks 与自动化钩子', scope: 'crates/kiana-hooks、kiana-session（hooks.rs、tool_policy.rs）、kiana-config。', checklist: `Claude Code hook 事件：PreToolUse、PostToolUse、UserPromptSubmit、Stop、SubagentStop、SessionStart、SessionEnd、PreCompact、Notification；matcher 语法；command 类型与 prompt 类型（LLM 判定）hook；输入 JSON（session_id、transcript_path、tool_input 等）；输出控制（exit code 2 阻断、JSON decision block/approve、additionalContext、updatedInput、continue/stopReason、suppressOutput）；超时；并行执行与去重；环境变量（CLAUDE_PROJECT_DIR）；配置位置分层与 /hooks 管理界面；安全（修改后需确认）。Codex：notify 外部程序；hooks（若有）。` },
  { key: '14-skills-agents-plugins', title: 'Skills、Subagent 与插件', scope: 'crates/kiana-resources、kiana-extensions、kiana-ext-api、kiana-builtin-extensions、kiana-session（subagent、plan_artifacts）、kiana-core。', checklist: `Skills：SKILL.md（name、description frontmatter）、渐进披露（只注入描述，按需读全文）、目录位置（用户/项目/插件）、附带脚本与资源、allowed-tools、模型自动选用与用户显式调用；Codex skills。Subagents：定义文件（.claude/agents/*.md：name、description、tools、model、prompt）、/agents 管理、Task 工具调用、并行多个、独立上下文、结果回传、后台 subagent、嵌套限制、内置类型（Explore、Plan、general-purpose）。插件：插件结构（命令、agents、skills、hooks、MCP 打包）、marketplace 添加与安装、启用/禁用、版本与更新、信任与安全。Kiana 的 JS 扩展体系与它们的对应关系。` },
  { key: '15-planning', title: '计划模式与任务追踪', scope: 'crates/kiana-session（plan 相关、work_api）、kiana-core、kiana-agent-core、kiana-tui。', checklist: `Plan 模式（只读探索、产出计划、用户批准后执行、ExitPlanMode）；计划文件持久化与编辑；Todo 工具（TodoWrite：pending/in_progress/completed、界面展示、/todos）；Codex update_plan 工具与计划展示；长任务分解与进度；任务完成判定与自检；中途调整计划；多步任务的检查点。说明 Kiana 的 Work / plan artifact 与这些的对应关系。` },
  { key: '16-models-auth', title: '模型、Provider 与认证', scope: 'crates/kiana-ai、kiana-config、kiana-coding-agent（CLI 参数）、kiana-interactive（/model、登录）。', checklist: `Provider 覆盖（Anthropic、OpenAI Responses/Chat、Google、Bedrock、Vertex、Azure、OpenRouter、Ollama/本地、DeepSeek 等 OpenAI 兼容）；自定义 provider 定义（base_url、wire_api、headers、env_key、查询参数）；登录方式（OAuth 订阅登录、API key、apiKeyHelper 脚本、凭据存储：系统 keychain 或文件、权限）；/login /logout；模型切换（/model、--model、别名、按会话/按 subagent 指定模型）；推理强度/thinking 预算；fast 模式；回退模型与重试；速率限制处理与退避；代理与自定义 CA；用量与费用（按模型计价、/cost、/usage 订阅额度）；模型元数据（上下文窗口、价格）维护方式。` },
  { key: '17-config', title: '配置系统本身', scope: 'crates/kiana-config 全部，以及所有读取配置的地方（grep 配置文件名、环境变量 KIANA_*、std::env::var、dirs/home 路径）、kiana-coding-agent 的参数解析。这一维度要穷尽地列出每个配置文件路径、格式、字段、优先级、环境变量、CLI 参数。', checklist: `Claude Code：settings.json 分层（企业托管 managed-settings.json > CLI 参数 > .claude/settings.local.json > .claude/settings.json > ~/.claude/settings.json）、数组合并规则、/config 交互界面、claude config 命令、JSON schema、环境变量清单（ANTHROPIC_*、CLAUDE_CODE_*、DISABLE_*）、env 字段注入。Codex：~/.codex/config.toml、profiles 与 --profile、-c key=value 覆盖、项目级 .codex/config.toml、CODEX_HOME、配置文档与校验。通用：配置校验与错误提示、未知字段警告、/doctor 诊断、配置迁移与版本、敏感值处理、配置热加载、项目信任。` },
  { key: '18-headless-sdk', title: '非交互模式、SDK 与协议', scope: 'crates/kiana-rpc-print、kiana-env、kiana-env-client、kiana-coding-agent，workspace 的 5 个二进制目标。', checklist: `claude -p 与 codex exec；输出格式（text / json / stream-json，Codex --json 事件流、--output-last-message、--output-schema 结构化输出）；stream-json 输入（多轮）；--max-turns、--allowedTools、--permission-mode 等 headless 参数；headless resume；退出码语义；Agent SDK（TS/Python，自定义工具、hooks、权限回调）；RPC/JSON-RPC 协议（Codex app-server）；daemon 模式；作为库嵌入。` },
  { key: '19-integrations', title: 'IDE、Git、代码审查与外部集成', scope: 'kiana-coding-agent、kiana-env、kiana-interactive、kiana-builtin-extensions、kiana-export，grep git/worktree/github/ide/vscode/lsp。', checklist: `IDE 集成（VS Code / JetBrains 扩展、选区与诊断共享、在 IDE 中显示 diff、/ide 连接）；git 感知（状态注入、commit、PR 创建、冲突处理、提交署名）；worktree 隔离运行；/review 代码审查（Codex 的 review 预设：对比分支、未提交改动、某次提交）；GitHub Actions / GitLab CI 集成、@claude 评论触发；Slack 等聊天集成；云端任务（Codex cloud、Claude Code web）；桌面应用；终端设置（/terminal-setup）。` },
  { key: '20-ops', title: '可观测、用量、诊断与分发', scope: 'crates/kiana-telemetry、kiana-evals、kiana-coding-agent，docs/release/。', checklist: `OpenTelemetry（metrics、logs、traces，导出器配置、属性、隐私开关）；用量与费用统计（/cost、/usage、按会话/按模型）；/status；/doctor 健康检查（安装、配置、认证、MCP、沙箱）；调试日志（--debug、日志文件位置）；/bug 问题反馈；遥测关闭开关；安装方式（脚本、npm、brew、二进制包）、自动更新、版本渠道（stable/latest）、release notes；评测框架（内部 eval、回归基准）；崩溃报告。` },
  { key: '21-platform', title: 'Work/Agent 平台（Kiana 差异化）', scope: 'crates/kiana-core、kiana-agent-core、kiana-session（work_api、subagent、work_lifecycle 相关）、kiana-durable，docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md、SPEC-V1.1-DELTA.md、docs/START_HERE.md。', checklist: `Work / Agent / Run / Context / Event 五抽象各自实现到什么程度；异构 agent（不同模型/不同外部 agent 如调用 codex、claude 作为 worker）；任务委派与编排；并行 Run；Work 生命周期（创建、暂停、恢复、验收）；事件流与持久化（durable）；验收/审批（approval-and-verification）；对最终用户可见的入口（命令、界面、CLI）有哪些；与 Claude Code subagent、Codex cloud task 的对比；怎样把这些做成用户感知得到的卖点。` },
]

const MAP_SCHEMA = {
  type: 'object',
  properties: {
    items: { type: 'array', items: { type: 'object', properties: {
      feature: { type: 'string', description: '具体到子能力，例如"@import 递归导入"而不是"记忆"' },
      reference: { type: 'string', description: 'Claude Code 与 Codex 各自怎么做（简述，含关键配置名）' },
      kiana_status: { type: 'string', enum: ['complete', 'partial', 'stub', 'missing'] },
      kiana_detail: { type: 'string', description: 'Kiana 现在怎么做；partial 要写缺什么' },
      evidence: { type: 'string', description: '路径+符号/行号；missing 写搜过的关键词和路径' },
      user_config: { type: 'string', description: '用户现在如何配置/启用它（文件、字段、环境变量、参数、命令），没有写"无"' },
    }, required: ['feature', 'reference', 'kiana_status', 'kiana_detail', 'evidence', 'user_config'] } },
    kiana_only: { type: 'array', items: { type: 'string' }, description: 'Kiana 有而两者没有的能力，带证据' },
    notes: { type: 'string' },
  },
  required: ['items', 'kiana_only', 'notes'],
}

const VERIFY_SCHEMA = {
  type: 'object',
  properties: { verdicts: { type: 'array', items: { type: 'object', properties: {
    feature: { type: 'string' },
    verdict: { type: 'string', enum: ['complete', 'partial', 'stub', 'missing'] },
    evidence: { type: 'string' },
  }, required: ['feature', 'verdict', 'evidence'] } } },
  required: ['verdicts'],
}

const SECTION_SCHEMA = {
  type: 'object',
  properties: {
    file: { type: 'string' },
    summary: { type: 'string', description: '3-5 句：本子系统现状与最关键的缺口' },
    top_gaps: { type: 'array', items: { type: 'object', properties: {
      feature: { type: 'string' }, priority: { type: 'string', enum: ['P0', 'P1', 'P2'] }, size: { type: 'string', enum: ['S', 'M', 'L'] }, status: { type: 'string' },
    }, required: ['feature', 'priority', 'size', 'status'] } },
    config_entries: { type: 'array', items: { type: 'string' }, description: '本子系统现有用户配置入口，一条一项' },
  },
  required: ['file', 'summary', 'top_gaps', 'config_entries'],
}

const sections = await pipeline(
  DIMS,
  d => agent(`${COMMON}

子系统：${d.title}
主要代码范围（不限于此，可全仓搜索）：${d.scope}
参照清单（逐项核对，清单之外你发现的相关子能力也要加进来）：
${d.checklist}

任务：把参照清单拆成具体子能力，逐项给出 Kiana 现状、证据和用户现在怎么配置它。宁可细，不要合并成大项。`, { label: `map:${d.key}`, phase: 'Map', schema: MAP_SCHEMA }),
  (m, d) => {
    if (!m) return null
    const doubtful = m.items.filter(i => i.kiana_status !== 'complete')
    if (!doubtful.length) return { m, v: { verdicts: [] } }
    return agent(`${COMMON}

另一位审阅者在"${d.title}"子系统判定下列功能在 Kiana 中缺失或不完整。请尽力反驳：在整个仓库里换关键词（中英文、同义词、TS 时代命名、配置键名）搜索，找到实现就给出更准确的状态与证据；也要核对他给的证据是否真的支持结论。认真搜过仍找不到才维持原判。

${JSON.stringify(doubtful.map(i => ({ feature: i.feature, kiana_status: i.kiana_status, kiana_detail: i.kiana_detail, evidence: i.evidence })), null, 1)}`, { label: `verify:${d.key}`, phase: 'Verify', schema: VERIFY_SCHEMA }).then(v => ({ m, v }))
  },
  (r, d) => {
    if (!r) return null
    const items = r.m.items.map(i => {
      const v = (r.v.verdicts || []).find(x => x.feature === i.feature)
      return v ? { ...i, verified_status: v.verdict, verified_evidence: v.evidence } : i
    })
    return agent(`${COMMON}

子系统：${d.title}
下面是该子系统的盘点（items）与反驳核实结果（verified_status 存在时以它为准，原判与核实冲突且你拿不准时，自己去代码里看一眼再定）：
${JSON.stringify({ items, kiana_only: r.m.kiana_only, notes: r.m.notes })}

请写一节中文 Markdown 报告，用 Write 工具写到 ${OUT}/${d.key}.md（这是 /tmp 下的报告目录，可以写），结构：
# ${d.title}
## 现状
一段话：已有什么、成熟度、关键证据路径。
## 功能清单
表格，列：子能力 | Claude Code | Codex | Kiana 现状（✅完整 / 🟡部分 / ⚪stub / ❌缺失） | 证据 | 优先级（P0 没有就不算可用的编码 agent / P1 达到两者水平 / P2 差异化或锦上添花） | 工作量（S/M/L） | 建议做法。每个子能力一行，不要合并。
## 用户现在怎么配置
列出本子系统现有的配置入口：文件路径、格式、字段、环境变量、CLI 参数、命令，以及当前存在的问题（分散、命名不一致、缺校验、无文档等）。
## 建议的配置形态
本子系统目标状态下用户怎么配置：给出具体示例（沿用 Kiana 现有配置格式演进，不要另起一套，除非说明理由）。
## Kiana 独有能力
（如有）
写完后返回结构化摘要。`, { label: `section:${d.key}`, phase: 'Section', schema: SECTION_SCHEMA })
  },
)

const ok = sections.map((s, i) => s ? { key: DIMS[i].key, title: DIMS[i].title, ...s } : null).filter(Boolean)
const failed = DIMS.filter((d, i) => !sections[i]).map(d => d.key)
if (failed.length) log(`未完成的子系统：${failed.join(', ')}`)

phase('Completeness')
const COMP_SCHEMA = { type: 'object', properties: { missing: { type: 'array', items: { type: 'object', properties: {
  feature: { type: 'string' }, belongs_to: { type: 'string' }, why: { type: 'string' },
}, required: ['feature', 'belongs_to', 'why'] } } }, required: ['missing'] }
const comp = await agent(`${COMMON}

${OUT}/ 下有按子系统写好的报告（${ok.map(s => s.key + '.md').join('、')}）。请通读这些文件，找出 Claude Code 或 Codex 具备、但所有小节都没有覆盖到的功能或子能力（包括细节项，例如某个 hook 事件、某个斜杠命令、某个配置键、某种交互）。必要时查官方文档确认。对每个遗漏项，到 Kiana 仓库里查一下现状。
然后把补充内容用 Write 写到 ${OUT}/22-addendum.md（表格同各小节格式，按所属子系统分组）。返回遗漏清单。`, { label: 'completeness', phase: 'Completeness', schema: COMP_SCHEMA })

phase('Synthesize')
const overview = await agent(`${COMMON}

${OUT}/ 下有 21 个子系统小节和一份补遗 22-addendum.md。各节摘要：
${JSON.stringify(ok.map(s => ({ key: s.key, title: s.title, summary: s.summary, top_gaps: s.top_gaps, config_entries: s.config_entries })))}

请先读需要的小节原文，再写两份文件：
1. ${OUT}/00-overview.md：总览。包含：(a) Kiana 当前整体成熟度一段话；(b) 跨子系统的路线图，P0 / P1 / P2 三张表（功能、所属子系统、现状、工作量、依赖），同类合并；(c) 建议的实施顺序（前 6–8 步，每步说明为什么排在这里、交付什么、怎么验证）；(d) Work/Agent 平台差异化如何变成用户卖点。
2. ${OUT}/00-config-design.md：统一配置设计。包含：(a) 现有全部配置入口汇总表（路径、格式、作用、优先级、读取代码位置），并列出问题；(b) 目标方案：配置目录布局（全局 / 项目共享 / 项目本地 / 企业托管）、文件格式选择及理由、分层优先级与合并规则（标量、数组、表）、profiles、CLI -c 覆盖、环境变量命名规范；(c) 一份完整的示例配置文件，覆盖模型与 provider、认证、审批与沙箱、权限规则、MCP、hooks、skills/命令/subagent/插件、记忆与项目指令、压缩、UI 与快捷键、遥测；以及项目指令文件和记忆目录的布局示例；(d) /config、/doctor、配置校验与 schema、未知键警告；(e) 从现有配置迁移的方案（版本号、自动迁移、备份、回滚），符合"已持久化数据必须迁移、版本化、可回滚"的约束。
示例必须从 Kiana 现有格式演进，现有格式有问题时说明理由再改。完成后返回两份文件各自的 5 行要点。`, { label: 'synthesize', phase: 'Synthesize' })

return { sections: ok.map(s => ({ key: s.key, summary: s.summary })), failed, completeness: comp, overview }
