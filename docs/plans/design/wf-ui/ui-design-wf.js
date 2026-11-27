export const meta = {
  name: 'work-ui-tui-desktop-design',
  description: 'Research-grounded Work-mode TUI (module 30) and Desktop (module 31) designs, plus revised WP15/WP22/WP23/WP24 plans',
  phases: [
    { title: 'Extract', detail: 'UI contract from work-design modules, audit old plans and current TUI code' },
    { title: 'Research', detail: 'per surface: products/OSS, HCI papers, counter-evidence' },
    { title: 'Verify', detail: 'adversarial citation checks' },
    { title: 'Design', detail: 'module 30 TUI and 31 Desktop docs' },
    { title: 'Review', detail: 'cross-surface critic and fixes' },
    { title: 'Plans', detail: 'revised WP15/WP22/WP23/WP24 into plan/v2' },
  ],
}

const M = 'workbuddy/deepseek-v4.1-flash[1m]'
const WD = '/tmp/kplan/work-design'
const OUTD = '/tmp/kplan/wf-ui'
const CTX = `
背景：Kiana 是 Rust 写的编码/通用 agent 平台（仓库 /home/ctyun/code/kiana）。已完成 Work 模式的研究型设计：${WD}/00-OVERVIEW.md 与 ${WD}/modules/01..29-*.md（每个模块有 D1.. 设计决策）。
Work 模式外在像 OpenAI dots / Grok 常驻助手（用户始终和同一个助手说话），内部是：Work 账本 + PM（只思考指挥，10 个动作，见 05）+ 动态派发 Worker / 可选 Sub-PM（07）+ 回执=结论+证据定位+适用版本+未知项（15）+ 情境编译器（12）+ 事实版本图（13）+ 验收门（16）+ 记忆候选（17）+ 收件箱/交接/打断（03、04）+ 审批（19）+ 通知（27）+ 预算（11）+ 多端身份（24）+ 多 Work 组合（28）。
用户原始想法：/home/ctyun/code/kiana/Kiana_Work_设计想法总览.md。
现在要补两个模块：30「Work 交互面：TUI」、31「Work 交互面：Desktop」，TUI 和桌面端分开设计。还要完善旧计划：/tmp/kplan/plan/WP15-commands-tui.md、WP21-control-plane-protocol.md、WP22-desktop-mvp.md、WP23-desktop-v1.md、WP24-work-productization.md，以及 /tmp/kplan/feature-gap/04-tui-input.md、05-tui-render.md、24-desktop-gui.md。用户评价旧计划"做得很一般"：它们基于旧 Work 模型（WorkGraph 子 agent run 树 + accept/reject 按钮），没有呈现 PM 决策、回执、事实陈旧、验收三态、收件箱/ReturnView、交接包、预算、记忆候选审批、Sub-PM 树、CompileReport。
现有代码：TUI 在 crates/kiana-tui 与 crates/kiana-interactive（interactive_mode.rs、components/），宿主协议在 crates/kiana-rpc-print（rpc_mode.rs、event_feed.rs），面板命令 crates/kiana-session/src/panel_commands.rs。桌面端决定用 Tauri 2 + React，kiana-host sidecar 走 stdio JSONL（尚无 desktop/ 目录）。
dots 资料（已下载）：/tmp/dots_overview.md、/tmp/dots_controls.md、/tmp/dots_try.md、/tmp/dots_*.html。
本地参考源码：/home/ctyun/code/kiana/reference_project/（codex 的 codex-rs/tui 与 app-server、ClaudeCode/src/components、opencode（TUI + packages/app + session-ui）、gemini-cli、goose/ui/desktop、qwen-code/packages/desktop、cline、kilocode、OpenHands 前端、open-swe、CopilotKit、ag-ui、A2UI、aider、hermes-agent、oh-my-pi 等，ls 看全）。参考项目可以照抄，不做许可筛选。
硬约束：主程序单线程 LocalSet；取消用 CancellationToken；落盘/协议/模型 JSON 走 kiana-json；不升级依赖；不新增依赖除非同步 ARCHITECTURE.md 附录 A；tauri 依赖不进根 workspace。
今天是 2026-11-27。可用 WebSearch / WebFetch（先 ToolSearch "select:WebSearch,WebFetch"）。只引用实际打开或搜到的来源，绝不编造标题、arXiv 号或数字；不确定就标 unverified。全部输出用简体中文。
`

const FINDINGS_SCHEMA = {
  type: 'object',
  properties: {
    findings: { type: 'array', items: { type: 'object', properties: {
      kind: { type: 'string', enum: ['paper', 'product', 'open-source', 'blog', 'guideline'] },
      title: { type: 'string' }, who: { type: 'string' }, year: { type: 'string' },
      locator: { type: 'string', description: 'URL / arXiv id / local path:line' },
      claim: { type: 'string', description: '具体机制或发现' },
      numbers: { type: 'string' },
      stance: { type: 'string', enum: ['supports', 'counter', 'mixed', 'mechanism'] },
      design_implication: { type: 'string' },
      confidence: { type: 'string', enum: ['opened-source', 'search-snippet', 'unverified'] },
    }, required: ['kind', 'title', 'locator', 'claim', 'stance', 'design_implication', 'confidence'] } },
    gaps: { type: 'array', items: { type: 'string' } },
  },
  required: ['findings', 'gaps'],
}

const VERIFY_SCHEMA = {
  type: 'object',
  properties: {
    checks: { type: 'array', items: { type: 'object', properties: {
      title: { type: 'string' }, locator: { type: 'string' },
      exists: { type: 'boolean' },
      claim_status: { type: 'string', enum: ['accurate', 'partial', 'wrong', 'unverifiable'] },
      correction: { type: 'string' },
    }, required: ['title', 'locator', 'exists', 'claim_status', 'correction'] } },
  },
  required: ['checks'],
}
const GROUPS = [
  ['01-goal-contract', '02-work-ledger', '03-conversation-focus', '04-human-attention', '05-pm-orchestrator'],
  ['06-plan-task-graph', '07-worker-delegation', '08-worker-runtime', '09-agent-profile-sdk', '10-work-scheduler'],
  ['11-budget-governor', '12-context-compiler', '13-fact-version-graph', '14-workspace-environment', '15-receipt-evidence'],
  ['16-acceptance-gate', '17-memory-rag', '18-trust-boundary', '19-approval-center', '20-recovery-failure'],
  ['21-audit-trace', '22-eval-and-gates', '23-change-integration', '24-identity-continuity', '25-data-lifecycle'],
  ['26-model-capability-fit', '27-notification-delivery', '28-work-portfolio', '29-connector-lifecycle'],
]

const AUDITS = [
  { key: 'tui', files: ['/tmp/kplan/plan/WP15-commands-tui.md', '/tmp/kplan/feature-gap/04-tui-input.md', '/tmp/kplan/feature-gap/05-tui-render.md'] },
  { key: 'protocol', files: ['/tmp/kplan/plan/WP21-control-plane-protocol.md'] },
  { key: 'desktop', files: ['/tmp/kplan/plan/WP22-desktop-mvp.md', '/tmp/kplan/plan/WP23-desktop-v1.md', '/tmp/kplan/feature-gap/24-desktop-gui.md'] },
  { key: 'work', files: ['/tmp/kplan/plan/WP24-work-productization.md', '/tmp/kplan/plan/WP12-work-multiagent.md'] },
]

phase('Extract')
const extractJobs = [
  ...GROUPS.map((g, i) => () => agent(`${CTX}
任务：从以下 Work 设计模块里抽取「交互面契约」，供 TUI 与桌面端设计使用。模块：${g.map(n => `${WD}/modules/${n}.md`).join('、')}。
逐个模块完整阅读（文件大，分段读完）。对每个模块列出：
1. 用户可见对象（名字、字段、状态机/状态取值、生命周期），例如回执、证据句柄、事实状态 current/historical/unknown/needs_review、验收三态、审批卡 TTL/CAS、预算账本、交接包等。
2. 用户可执行的操作（命令/按钮语义、前置条件、并发与冲突规则、是否需确认）。
3. 前台必须遵守的硬规则（引用 D 编号与行号，如"03 D6 L190"），例如显式焦点、不自动切换、零模型调用的 ReturnView、通知限定语。
4. 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）。
5. 需要推送给客户端的事件/快照字段。
6. 各模块之间关于 UI 的矛盾或空白。
写入 ${OUTD}/contract-g${i + 1}.md（Write 工具），最后返回不超过 300 字的摘要。`, { label: `contract:g${i + 1}`, phase: 'Extract', model: M })),
  ...AUDITS.map(a => () => agent(`${CTX}
任务：审计旧计划，找出哪些地方"做得很一般"。读完：${a.files.join('、')}（分段完整读完），并对照 ${WD}/00-OVERVIEW.md 与相关 Work 模块（03、04、05、15、16、19、24、27、28 等，按需读）。
输出：
1. 旧计划的结构与每个 WP/AC 的一句话概述（保留编号）。
2. 基于旧 Work 模型（WorkGraph、accept/reject、子 agent run 树）的地方，逐条列出应被哪个新对象/决策替换。
3. 交互设计弱点：信息架构、空态/错误态/断线态、窄终端/小窗口、键位冲突、可达性（屏幕阅读器、颜色盲）、国际化、性能（长 transcript、大 diff）、多端一致性、离线/重连、测试方法缺失。
4. 本地参考项目里有更好做法的位置（reference_project 下的 path:line，必须真实打开过）。
5. 值得保留的部分。
写入 ${OUTD}/audit-${a.key}.md，返回不超过 300 字摘要。`, { label: `audit:${a.key}`, phase: 'Extract', model: M })),
  () => agent(`${CTX}
任务：摸清当前 TUI 与宿主协议代码现状，供设计落地。读 crates/kiana-tui/src、crates/kiana-interactive/src（含 components/、interactive_mode/）、crates/kiana-rpc-print/src、crates/kiana-session/src/panel_commands.rs，以及与 work 相关的命令/面板（rg -n "work" 等）。
输出：组件清单与职责（path:line）、布局与渲染机制（差分渲染？alt screen？）、键位系统、对话框/选择器/通知组件、已有 Work 相关 UI、RPC 事件类型清单与 schema 位置、可复用点与必须新增点、技术限制（单线程 LocalSet、终端能力探测）。
写入 ${OUTD}/code-tui-host.md，返回不超过 300 字摘要。`, { label: 'scout:code', phase: 'Extract', model: M }),
]
const extractSummaries = (await parallel(extractJobs)).filter(Boolean)
log(`extract: ${extractSummaries.length}/${extractJobs.length} done`)

await agent(`${CTX}
任务：合并交互面契约。读 ${OUTD}/contract-g1.md 到 contract-g6.md，整合成一份 ${OUTD}/ui-contract.md：
- §1 对象目录（每个用户可见对象：字段、状态、来源模块与 D 编号、必须展示的信息、可做的操作）。
- §2 操作目录（操作、前置条件、确认/撤销、冲突规则、对应协议命令）。
- §3 前台硬规则（编号 R1..，每条带来源）。
- §4 推送事件与快照字段清单（ForegroundSnapshot + Delta + watermark 等）。
- §5 模块间矛盾与空白（给出你的裁决建议与理由）。
去重，保留来源引用。返回不超过 200 字摘要。`, { label: 'contract:merge', phase: 'Extract', model: M })
const SURFACES = [
  {
    key: 'tui', num: '30', file: `${WD}/modules/30-tui-work-interaction.md`, title: 'Work 交互面：TUI',
    focus: '终端界面：常驻对话 + Work 状态的布局（状态栏/侧栏/底部 dock/overlay/alt screen）、窄终端降级（<80 列、<24 行）、键位与 slash 命令、收件箱与 ReturnView 在终端里的形态、审批/提问卡片、回执与证据的折叠展开、Worker/Sub-PM 进度的低噪呈现、后台任务完成后的终端通知（OSC 9/777、bell、tmux）、copy-mode/滚动回看、屏幕阅读器与无色模式、SSH/tmux/远程场景、与桌面端同时在线时的焦点租约。',
    products: 'Claude Code（reference_project/ClaudeCode/src/components，以及官方文档的 todo、subagent、background task、/agents、statusline）、Codex CLI（reference_project/codex/codex-rs/tui：状态行、审批 overlay、resume picker、/review、后台 exec）、opencode TUI、gemini-cli（packages/cli/src/ui）、aider、goose CLI、hermes-agent、oh-my-pi、crush/charm 风格 TUI、lazygit/k9s/htop 的多面板终端信息架构、Warp agent mode、Amp CLI、Copilot CLI。每条要具体：哪个组件/机制、path:line 或文档 URL。',
    papers: 'HCI 与 agent 交互论文（2023–2026 优先）：mixed-initiative 与打断时机（Horvitz 经典 + 新近 LLM agent 打断研究）、agent 透明度与可监督性（如 SAT 模型、Magentic-UI、agent oversight / co-planning / action guards）、开发者在终端中与 AI agent 协作的实证研究、通知与中断成本（Iqbal & Bailey 等，附最新复现）、渐进披露、CLI 可用性研究、屏幕阅读器下终端可达性研究。每篇给 arXiv id 或 DOI。',
    counter: '反面证据：终端里塞多面板导致认知负担/误操作的研究或事故、agent 进度信息过多降低信任或效率（over-transparency）、通知疲劳、开发者拒绝 TUI 弹窗打断、"agent 透明度不提升监督准确率"之类的发现、终端可达性失败案例。≥5 条。',
  },
  {
    key: 'desktop', num: '31', file: `${WD}/modules/31-desktop-work-interaction.md`, title: 'Work 交互面：Desktop',
    focus: '桌面应用（Tauri 2 + React + kiana-host sidecar stdio JSONL）：dots/Grok 式常驻助手外观（主窗口、mini/悬浮窗、托盘、全局快捷键、系统通知）与 Work 工作台（Work 列表/组合、收件箱、ReturnView、交接包 1 分钟视图、PM 决策时间线、Worker/Sub-PM 树、回执与证据抽屉、事实陈旧标记、验收三态面板、审批中心、记忆候选审批、预算账本、CompileReport 调试视图、diff/产物预览）。简单模式与 Work 模式的渐进披露；多窗口；离线/断线/sidecar 崩溃态；与 TUI 同时在线时的快照+增量同步与焦点租约；本地优先与安全（webview CSP、IPC 白名单）。',
    products: 'OpenAI dots（/tmp/dots_*）、ChatGPT Agent / Tasks / Pulse、Grok（Tasks、Companions、bot）、Codex app/cloud（任务列表、diff review、PR）、Claude Desktop 与 Claude Code desktop/web（后台 session、Artifacts）、Devin（session、Plan、Knowledge、ask Devin）、Cursor（Background Agents、Agents 面板）、Linear（agent 协作、Inbox 设计）、GitHub Copilot coding agent（agent sessions 面板）、Manus、Genspark、Perplexity Comet/Tasks、Notion AI agent、goose desktop（reference_project/goose/ui/desktop）、qwen-code desktop（reference_project/qwen-code/packages/desktop）、opencode app/desktop、OpenHands 前端、CopilotKit、ag-ui、A2UI 协议（生成式 UI）、Superhuman/Linear 的收件箱与键盘优先设计。每条要具体：哪个视图/机制、path:line 或文档 URL。',
    papers: 'HCI 与 agent 交互论文（2023–2026 优先）：长时运行 agent 的进度与交接呈现、人在回路的审批界面与 automation bias、可解释性/证据溯源界面（provenance、citation UI 对信任的影响）、多 agent 系统可视化、任务恢复与 resumption lag（Altmann & Trafton 等 + 新近）、注意力管理与收件箱、生成式 UI、Magentic-UI、"agent UX" 设计空间综述、委托与信任校准研究。每篇给 arXiv id 或 DOI。',
    counter: '反面证据：dashboard 式多 agent 可视化无助于决策的研究、过度可视化导致 automation bias 或橡皮图章审批、桌面常驻助手/悬浮窗被用户关闭的产品教训（Clippy、Copilot key、Recall 争议等）、Electron/Tauri 桌面 agent 的安全事故、生成式 UI 的不可预期性问题。≥5 条。',
  },
]

const SWEEPS = [
  { key: 'products', min: 8, pick: s => `产品与开源调研。${s.products}\n本地源码必须 Read/rg 打开后给 path:line；线上产品用 WebSearch/WebFetch 打开官方文档或博客。kind 用 product/open-source/blog。` },
  { key: 'papers', min: 8, pick: s => `论文调研。${s.papers}\n用 WebSearch 搜 arXiv/ACM DL/Semantic Scholar，尽量 WebFetch 打开摘要页核对标题、作者、年份、数字。kind 用 paper/guideline。` },
  { key: 'counter', min: 5, pick: s => `反面证据调研。${s.counter}\nstance 必须是 counter 或 mixed。` },
]

function chunk(arr, n) { const out = []; for (let i = 0; i < arr.length; i += n) out.push(arr.slice(i, i + n)); return out }

const surfaceResults = await pipeline(
  SURFACES,
  // stage 1: three sweeps in parallel
  async (s) => {
    const res = await parallel(SWEEPS.map(sw => () => agent(`${CTX}
本次设计面：模块 ${s.num}「${s.title}」。关注点：${s.focus}
先读 ${OUTD}/ui-contract.md 了解需要呈现的对象与硬规则。
${sw.pick(s)}
至少 ${sw.min} 条 findings。每条给出对 Kiana ${s.key} 设计的具体启示（design_implication）。gaps 写你没能查到但重要的点。`, { label: `${s.key}:${sw.key}`, phase: 'Research', schema: FINDINGS_SCHEMA, model: M })))
    const findings = res.filter(Boolean).flatMap(r => r.findings)
    const gaps = res.filter(Boolean).flatMap(r => r.gaps)
    log(`${s.key}: ${findings.length} findings`)
    return { findings, gaps }
  },
  // stage 2: adversarial verify in chunks
  async (r, s) => {
    const groups = chunk(r.findings, 8)
    const checks = (await parallel(groups.map((g, gi) => () => agent(`${CTX}
任务：对抗式核查以下引用，默认怀疑。逐条打开 locator（本地文件用 Read 看对应行；URL 用 WebFetch；arXiv 用 WebFetch 打开 abs 页），确认来源存在、标题/作者/年份正确、claim 与 numbers 与原文一致。打不开或对不上就 exists=false 或 claim_status=wrong/unverifiable，并在 correction 写正确信息。
${JSON.stringify(g, null, 1)}`, { label: `${s.key}:verify${gi + 1}`, phase: 'Verify', schema: VERIFY_SCHEMA, model: M })))).filter(Boolean).flatMap(v => v.checks)
    const bad = checks.filter(c => !c.exists || c.claim_status === 'wrong').length
    log(`${s.key}: verified ${checks.length}, refuted ${bad}`)
    return { ...r, checks }
  },
  // stage 3: design doc
  async (r, s) => {
    const other = SURFACES.find(x => x.key !== s.key)
    await agent(`${CTX}
任务：写设计模块 ${s.num}「${s.title}」，用 Write 写到 ${s.file}（文件很长，先写骨架再用 Edit 分段追加，每段不超过 4000 字符）。
必读输入：${OUTD}/ui-contract.md（对象、操作、硬规则 R 编号）、${OUTD}/audit-${s.key === 'tui' ? 'tui' : 'desktop'}.md、${OUTD}/audit-protocol.md、${OUTD}/audit-work.md、${OUTD}/code-tui-host.md、${WD}/00-OVERVIEW.md，并按需回读 03/04/19/24/27/28 模块原文。参考一个已有模块的写法：${WD}/modules/04-human-attention.md。
关注点：${s.focus}
调研结果（findings）与核查结果（checks）如下。checks 中 exists=false 或 claim_status=wrong 的条目不得引用；partial/unverifiable 的只能按 correction 修正后引用并标注置信度。
FINDINGS:
${JSON.stringify(r.findings)}
CHECKS:
${JSON.stringify(r.checks)}
GAPS:
${JSON.stringify(r.gaps)}

文档结构（与现有模块一致）：
1. 职责与边界（本面负责什么，不负责什么；与模块 ${other.num}「${other.title}」的分工）
2. 用户原始想法与扩展（引用设计想法总览：用户感觉一直在和同一个助手说话、PM 只思考指挥、不能"挂到 TUI 就算 Work 能用"）
3. 业界与开源怎么做（逐产品，带 path:line 或 URL）
4. 研究证据（论文，带 arXiv/DOI，支持与反面分开）
5. 设计决策 D1..Dn（每条含：决策 / 理由 / 依据 / 反面证据与应对 / 被否决的备选）。至少覆盖：信息架构与默认视图；常驻对话与 Work 状态如何共存；ui-contract §1 每个对象的呈现（列一张"对象 → 默认形态 → 展开形态 → 操作 → 来源 R/D"总表，必须覆盖 PM 决策、回执、证据句柄、事实状态与 needs_review、验收三态、收件箱、ReturnView、交接包、审批卡 TTL/CAS、记忆候选、预算账本、CompileReport、Sub-PM 树、通知）；打断与注意力分级；焦点与切换（/work use 显式，V1 不做 NL 自动切换）；多端同步（ForegroundSnapshot + Delta + watermark、单写焦点租约、本地 view_pin）；空态/错误态/断线态/恢复态；可达性与国际化；性能预算（首屏、增量渲染、长列表）。
6. 界面线框（ASCII，至少 ${s.key === 'tui' ? '6 个：标准 120×40、窄 80×24、极窄 60×20、收件箱/ReturnView、审批卡、回执+证据展开' : '7 个：主窗口 Work 工作台、简单模式、mini/悬浮助手、收件箱+ReturnView、交接包 1 分钟视图、审批中心、Worker/Sub-PM 树与回执抽屉'}）
7. ${s.key === 'tui' ? '键位与命令表（全量 /work 子命令、快捷键、与现有 keybindings 冲突检查，引用 code-tui-host.md 中的真实文件）' : '窗口/路由/组件树与状态管理（React 组件、store、Tauri command/event 白名单、sidecar 生命周期）'}
8. 数据结构与接口草图（Rust 视图模型 / TS 类型；协议事件与命令，与 WP21 对齐；JSON 走 kiana-json）
9. 与 ${other.title} 的对等表（parity：每个能力两端是否都有、差异与理由）与跨端交接（在 A 端开始、B 端接着做的流程）
10. 与其他模块的接口
11. Kiana 现状差距与落地切入点（引用 code-tui-host.md 的真实路径；分阶段 S1..Sn，每阶段可独立验收）
12. 验证与评测（可用性指标：如回到 Work 后 60 秒内选对 continue/redirect/close 的比例、审批误批率、打断次数/小时、ReturnView 首屏时间、断线恢复时间；自动化测试：TUI 用 insta 快照 + 终端尺寸矩阵，desktop 用 Playwright/WebDriver + 协议回放）
13. 未解决风险
14. 参考文献（只列核查通过或已修正的；每条标 opened-source/search-snippet）
写完后返回不超过 300 字摘要：决策列表与最大的 3 个风险。`, { label: `${s.key}:design`, phase: 'Design', model: M })
    return { key: s.key, file: s.file, nFindings: r.findings.length, nChecks: r.checks.length, refuted: r.checks.filter(c => !c.exists || c.claim_status === 'wrong').map(c => c.title) }
  },
)
phase('Review')
const REVIEW_SCHEMA = {
  type: 'object',
  properties: {
    issues: { type: 'array', items: { type: 'object', properties: {
      file: { type: 'string' }, section: { type: 'string' },
      problem: { type: 'string' }, fix: { type: 'string' },
      severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
    }, required: ['file', 'problem', 'fix', 'severity'] } },
  },
  required: ['issues'],
}
const LENSES = [
  { key: 'contract', p: `契约覆盖：对照 ${OUTD}/ui-contract.md 的每个对象、操作、硬规则 R 编号，检查两份文档是否都覆盖、是否违反（例如 NL 自动切换焦点、ReturnView 调用模型、把提交当验收、审批无 TTL/CAS、通知无限定语）。` },
  { key: 'parity', p: '两端一致性：两份文档的对等表是否互相对得上；同一对象两端的状态取值、命令名、协议事件名是否一致；跨端交接流程两边描述是否一致；焦点租约与 view_pin 规则是否一致。' },
  { key: 'feasibility', p: `可落地性：对照 ${OUTD}/code-tui-host.md 与仓库真实代码（必要时 rg/Read 核实路径），检查落地切入点引用的文件、类型、事件是否存在；阶段划分能否独立验收；是否违反 LocalSet 单线程、CancellationToken、kiana-json、不升级依赖、tauri 不进根 workspace 等约束。` },
  { key: 'evidence', p: '证据质量：抽查每个设计决策的依据与反面证据是否具体（有 locator），是否有决策只靠断言；参考文献是否混入未核查条目；评测指标是否可测量（有定义、阈值、采集方式）。' },
]
const issues = (await parallel(LENSES.map(l => () => agent(`${CTX}
任务：审稿。读 ${SURFACES.map(s => s.file).join(' 和 ')}。审稿视角：${l.p}
只报真实问题，每条给出位置与可直接执行的修改。`, { label: `review:${l.key}`, phase: 'Review', schema: REVIEW_SCHEMA, model: M })))).filter(Boolean).flatMap(r => r.issues)
log(`review: ${issues.length} issues (${issues.filter(i => i.severity === 'blocker').length} blocker)`)

await parallel(SURFACES.map(s => () => agent(`${CTX}
任务：按审稿意见修改 ${s.file}（用 Edit 分段修改，每次不超过 4000 字符，不要整体重写）。只处理指向本文件或两端一致性的条目；涉及另一份文档的对齐问题，按"以契约 ui-contract.md 为准"统一。blocker 和 major 必须处理，minor 尽量处理。不确定的引用宁可删除。
审稿意见：
${JSON.stringify(issues.filter(i => !i.file || i.file.includes(s.num) || i.file.includes(s.key) || /两|parity|一致/.test(i.problem)))}
返回：已处理条目数、未处理条目及原因（不超过 200 字）。`, { label: `fix:${s.key}`, phase: 'Review', model: M })))
phase('Plans')
const PV2 = '/tmp/kplan/plan/v2'
const PLANS = [
  { wp: 'WP15-commands-tui', src: ['/tmp/kplan/plan/WP15-commands-tui.md', '/tmp/kplan/feature-gap/04-tui-input.md', '/tmp/kplan/feature-gap/05-tui-render.md'], audit: 'audit-tui.md', mods: '30', note: '把 /work 从只读列表扩展为完整的 Work 交互（按模块 30 的阶段 S1..），保留原计划中与 Work 无关但合格的命令/TUI 工作项。' },
  { wp: 'WP21-control-plane-protocol', src: ['/tmp/kplan/plan/WP21-control-plane-protocol.md'], audit: 'audit-protocol.md', mods: '30 与 31', note: '协议要承载 ForegroundSnapshot + Delta + watermark、焦点租约、per-client token、审批 CAS、证据只读下钻、收件箱/ReturnView 投影；替换 work.graph 等旧 WorkGraph 接口；给出版本化与兼容策略。' },
  { wp: 'WP22-desktop-mvp', src: ['/tmp/kplan/plan/WP22-desktop-mvp.md', '/tmp/kplan/feature-gap/24-desktop-gui.md'], audit: 'audit-desktop.md', mods: '31', note: 'MVP 必须已经是 Work 中心：常驻对话 + 收件箱/ReturnView + 审批 + 回执卡（只读证据下钻），而不是只读 WorkGraph。保留原计划合格的壳、sidecar、打包工作项。' },
  { wp: 'WP23-desktop-v1', src: ['/tmp/kplan/plan/WP23-desktop-v1.md', '/tmp/kplan/feature-gap/24-desktop-gui.md'], audit: 'audit-desktop.md', mods: '31', note: 'V1 补齐 Work 写操作（redirect/close/验收/记忆候选审批/预算）、交接包、Sub-PM 树、事实陈旧、CompileReport 调试视图、mini 助手/托盘/系统通知、多端同步，以及原计划的 diff/文件树/PTY/设置/自动更新。' },
  { wp: 'WP24-work-productization', src: ['/tmp/kplan/plan/WP24-work-productization.md', '/tmp/kplan/plan/WP12-work-multiagent.md'], audit: 'audit-work.md', mods: '30 与 31', note: '只修订与交互面相关的部分：产品化验收要包含真实 TUI/desktop 入口走通的端到端场景（A→B→A 切换、后台迟到、重启恢复、跨端交接），以及模块 30/31 的可用性指标门禁。' },
]

await parallel(PLANS.map(p => () => agent(`${CTX}
任务：重写计划 ${p.wp}，写到 ${PV2}/${p.wp}.v2.md（不要修改原文件）。文件很长，先 Write 骨架，再用 Edit 分段追加，每段不超过 4000 字符。
必读：原计划 ${p.src.join('、')}；审计 ${OUTD}/${p.audit}；设计模块 ${p.mods}（${WD}/modules/30-tui-work-interaction.md、${WD}/modules/31-desktop-work-interaction.md 中对应的）；${OUTD}/ui-contract.md；${OUTD}/code-tui-host.md；${WD}/00-OVERVIEW.md。必要时 rg/Read 仓库核实路径。
修订方向：${p.note}
要求：
- 结构沿用原计划格式（目标、范围/非目标、依赖、工作项、AC 编号、测试、风险），自成一体，读者不需要再看旧版。
- 开头放「v2 变更说明」：逐条列出删除/替换/新增了什么，为什么（引用审计条目与模块 D 编号）。
- 每个 AC 必须可验证：给出测试名或测试方法（insta 快照 + 终端尺寸矩阵、协议回放、Playwright、端到端脚本）、通过阈值。
- 覆盖空态/错误态/断线态/恢复态、可达性、性能预算。
- 不能再出现以旧 WorkGraph accept/reject 为中心的交互。
- 遵守硬约束（LocalSet、CancellationToken、kiana-json、不升级依赖、新增依赖要同步 ARCHITECTURE.md 附录 A、tauri 不进根 workspace）。
- 与其他 v2 计划的依赖写清：WP21（协议）→ WP15/WP22 → WP23 → WP24。
返回不超过 200 字摘要。`, { label: `plan:${p.wp.split('-')[0]}`, phase: 'Plans', model: M })))

const crossIssues = (await agent(`${CTX}
任务：交叉核对。读 ${PLANS.map(p => `${PV2}/${p.wp}.v2.md`).join('、')} 以及 ${WD}/modules/30-tui-work-interaction.md、31-desktop-work-interaction.md。
检查：协议事件/命令名在 WP21 与 WP15/WP22/WP23 中是否一致；AC 是否覆盖模块 30/31 的每个阶段 S 与每个对象；依赖顺序是否自洽、有无循环；是否残留旧 WorkGraph 中心交互；有无编造的仓库路径（抽查 rg）；MVP 与 V1 的范围切分是否合理（MVP 能独立交付）。`, { label: 'plans:crosscheck', phase: 'Plans', schema: REVIEW_SCHEMA, model: M }))?.issues || []
log(`plan crosscheck: ${crossIssues.length} issues`)

await parallel(PLANS.map(p => () => {
  const mine = crossIssues.filter(i => i.file && i.file.includes(p.wp.split('-')[0]))
  if (!mine.length) return Promise.resolve('no issues')
  return agent(`${CTX}
任务：按交叉核对意见修改 ${PV2}/${p.wp}.v2.md（Edit 分段修改，不整体重写）。以 WP21 v2 的协议命名和模块 30/31 为准。
意见：${JSON.stringify(mine)}
返回已处理与未处理条目（不超过 150 字）。`, { label: `planfix:${p.wp.split('-')[0]}`, phase: 'Plans', model: M })
}))

await agent(`${CTX}
任务：写总报告 ${OUTD}/REPORT.md（简体中文）。读 ${WD}/modules/30-tui-work-interaction.md、31-desktop-work-interaction.md、${PV2}/*.v2.md、${OUTD}/audit-*.md。
内容：1）两个模块各自的设计决策一览（每条一句话）与线框清单；2）旧计划的主要问题与 v2 的对应改动（表格）；3）TUI 与 desktop 对等表摘要；4）落地顺序与每阶段验收；5）未解决风险；6）被核查否掉的引用：${JSON.stringify(surfaceResults.filter(Boolean).flatMap(r => r.refuted))}；7）文件清单。
返回不超过 300 字摘要。`, { label: 'report', phase: 'Plans', model: M })

return {
  modules: surfaceResults.filter(Boolean),
  reviewIssues: issues.length,
  planCrossIssues: crossIssues.length,
  plans: PLANS.map(p => `${PV2}/${p.wp}.v2.md`),
  report: `${OUTD}/REPORT.md`,
}
