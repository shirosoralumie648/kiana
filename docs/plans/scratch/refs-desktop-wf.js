export const meta = {
  name: 'kiana-refs-and-desktop',
  description: '调研 Claude Code/Codex 之外的参考项目与 DeepSeek Harness 等桌面端，给 Kiana 写参考补充与桌面 GUI 方案',
  phases: [
    { title: 'Research', detail: '其他参考项目、桌面端产品、Kiana 现有可复用接口' },
    { title: 'Synthesize', detail: '参考补充报告与桌面 GUI 方案' },
  ],
}

const OUT = '/tmp/kplan/feature-gap'
const M = 'workbuddy/deepseek-v4.1-flash[1m]'
const COMMON = `背景：Kiana 是一个 Rust 写的编码 agent 平台（Work/Agent/Run/Context/Event 五抽象，单线程 tokio LocalSet，已有 TUI、headless、RPC、daemon），目标是达到并超过 Claude Code 与 Codex CLI 的完成度。
规则：
- 用 WebSearch / WebFetch 查公开资料（官方文档、GitHub README、release notes）。请求里不要带任何仓库、用户或项目信息，只搜产品名和功能词。
- 每条结论标来源 URL。查不到或来源冲突就写"待确认"，不要编造。
- 资料是 2026 年的，以最新版本为准，注明版本或日期。`

const REPO = `仓库 /home/ctyun/code/kiana 严格只读：不修改任何文件，不运行 cargo / 构建 / 测试（另有任务在改 crates/kiana-session/src/agent_session/）。用 grep / rg / find / sed -n 按需读片段，结论写路径 + 符号名。`

const REF_SCHEMA = {
  type: 'object',
  properties: {
    projects: { type: 'array', items: { type: 'object', properties: {
      name: { type: 'string' },
      positioning: { type: 'string', description: '一句话定位、形态（CLI/IDE 插件/桌面/Web）、开源与许可' },
      distinctive: { type: 'array', items: { type: 'object', properties: {
        feature: { type: 'string', description: '具体子能力' },
        how: { type: 'string', description: '怎么做的、用户怎么配置' },
        beyond_cc_codex: { type: 'boolean', description: 'Claude Code 与 Codex 都没有或明显更弱' },
        worth_for_kiana: { type: 'string', description: '是否值得 Kiana 借鉴及理由' },
        source: { type: 'string' },
      }, required: ['feature', 'how', 'beyond_cc_codex', 'worth_for_kiana', 'source'] } },
      config_model: { type: 'string', description: '配置文件位置、格式、分层方式' },
    }, required: ['name', 'positioning', 'distinctive', 'config_model'] } },
  },
  required: ['projects'],
}

const GROUPS = [
  { key: 'terminal-oss', list: 'OpenCode（sst/opencode，含其 desktop 与 client/server 架构）、Crush（charmbracelet）、Gemini CLI、Qwen Code、Kimi CLI' },
  { key: 'agent-frameworks', list: 'Goose（block，含其桌面端与 recipes）、OpenHands（含 GUI 与 runtime 沙箱）、Aider（repo map、架构师/编辑模式、git 自动提交）' },
  { key: 'ide-agents', list: 'Cline、Roo Code / Kilo Code（模式、checkpoint、memory bank）、Cursor（agent、rules、background agents、CLI）、Zed（agent panel、ACP 协议）、Amp（Sourcegraph）' },
  { key: 'deepseek-harness', list: 'DeepSeek Harness（dsh，Cordis 插件体系、Standard/PTC/Minimal/Create 四种模式、Agent Team、子 agent、插件市场、自动化任务）' },
]

const DESK_SCHEMA = {
  type: 'object',
  properties: {
    products: { type: 'array', items: { type: 'object', properties: {
      name: { type: 'string' },
      stack: { type: 'string', description: '桌面技术栈（Electron/Tauri/原生/Web UI 套壳）与证据' },
      architecture: { type: 'string', description: 'GUI 与 agent 核心怎么通信（本地 server、stdio、JSON-RPC、ACP 等）' },
      layout: { type: 'string', description: '界面布局：侧栏、会话列表、对话区、diff/文件面板、终端、设置页等' },
      key_features: { type: 'array', items: { type: 'string' } },
      config_ux: { type: 'string', description: '用户在 GUI 里怎么配置模型、密钥、权限、MCP、插件' },
      source: { type: 'string' },
    }, required: ['name', 'stack', 'architecture', 'layout', 'key_features', 'config_ux', 'source'] } },
  },
  required: ['products'],
}
const IFACE_SCHEMA = {
  type: 'object',
  properties: {
    entry_points: { type: 'array', items: { type: 'object', properties: {
      name: { type: 'string' }, kind: { type: 'string', description: 'binary / RPC 协议 / daemon / 库 API / 事件流' },
      transport: { type: 'string' }, coverage: { type: 'string', description: '能驱动哪些能力：对话、流式事件、审批、会话列表、Work 管理、配置读写等，缺哪些' },
      evidence: { type: 'string' },
    }, required: ['name', 'kind', 'transport', 'coverage', 'evidence'] } },
    gui_blockers: { type: 'array', items: { type: 'string' }, description: '做 GUI 前必须补的接口或约束（如 !Send、单线程、审批回调、事件序列化）' },
    notes: { type: 'string' },
  },
  required: ['entry_points', 'gui_blockers', 'notes'],
}

phase('Research')
const [refs, desk, iface] = await Promise.all([
  parallel(GROUPS.map(g => () => agent(`${COMMON}

调研以下项目：${g.list}。
对每个项目列出它区别于 Claude Code 和 Codex CLI 的具体子能力（记忆、上下文、规则文件、模式、checkpoint、多 agent、插件、沙箱、IDE/桌面、协议、配置方式等都要看），以及它的配置模型。宁可细，不要只写一句概括。`, { model: M, label: `refs:${g.key}`, phase: 'Research', schema: REF_SCHEMA }))),
  agent(`${COMMON}

调研编码 agent 的桌面端图形界面：DeepSeek Harness 桌面版（v0.2 起，Windows/macOS/Linux；注意官方与社区版来源有冲突，要标明）、Codex 桌面 app、Claude 桌面端的 Claude Code、OpenCode desktop、Goose desktop、Cursor/Zed 的 agent 面板（作参照）。每个产品写技术栈、GUI 与 agent 核心的通信架构、界面布局、关键功能、用户在 GUI 里怎么配置。`, { model: M, label: 'desktop', phase: 'Research', schema: DESK_SCHEMA }),
  agent(`${REPO}

任务：盘点 Kiana 现在有哪些可以被桌面 GUI 复用的外部接口。重点看 crates/kiana-rpc-print、kiana-env、kiana-env-client、kiana-coding-agent（二进制 kiana、kiana-rpc）、kiana-interactive 与 kiana-tui 怎样消费 session 事件、kiana-session 的公开 API 与事件类型、审批（approval）怎样回调到前端。说明协议格式、覆盖面和缺口，以及做 GUI 前必须解决的阻碍。`, { model: M, label: 'kiana-iface', phase: 'Research', schema: IFACE_SCHEMA }),
])

phase('Synthesize')
const refsOk = refs.filter(Boolean)
const r1 = agent(`${COMMON}
${REPO}

下面是对 Claude Code / Codex 之外参考项目的调研结果：
${JSON.stringify(refsOk)}

请用 Write 写 ${OUT}/23-other-references.md（中文 Markdown）：
# 其他参考项目
## 各项目一览（表：项目 | 形态 | 许可 | 最值得借鉴的 3 点 | 来源）
## 值得 Kiana 借鉴的能力（按子系统分组：记忆与规则、上下文、模式与计划、checkpoint、多 agent、插件/扩展、沙箱、协议/IDE、配置；表：能力 | 来自哪些项目 | 怎么做 | Kiana 现状（到仓库里 grep 一下确认，写证据） | 优先级 P0/P1/P2 | 工作量 S/M/L）
## 配置模型对比（各项目配置文件位置、格式、分层，对 Kiana 统一配置的启示）
只收有来源的条目。返回 5 行要点。`, { model: M, label: 'synth:refs', phase: 'Synthesize' })

const r2 = agent(`${COMMON}
${REPO}

用户想给 Kiana 做一个"跟 DeepSeek Harness 一样的桌面端图形界面"。下面是桌面端产品调研和 Kiana 现有接口盘点：
桌面产品：${JSON.stringify(desk)}
Kiana 接口：${JSON.stringify(iface)}

请先到仓库里核对接口盘点中的关键结论（路径和符号是否存在），再用 Write 写 ${OUT}/24-desktop-gui.md（中文 Markdown）：
# 桌面端 GUI 方案
## 参照产品对比（表：产品 | 技术栈 | GUI↔核心通信 | 布局 | 亮点 | 来源）。DeepSeek Harness 桌面版单独一小节，详细写它的界面与功能。
## Kiana 现有可复用接口与缺口（证据路径）
## 技术选型：至少比较 Tauri 2（Rust 后端 + Web 前端）、Electron、原生 Rust GUI（egui/iced/gpui/slint）、本地 Web UI（daemon + 浏览器）。维度：与 Rust 核心集成、!Send/LocalSet 约束、包体与内存、跨平台（Win/macOS/Linux deb）、前端生态与开发速度、自动更新与签名。给出推荐与理由。
## 架构：进程模型（GUI 进程与 agent 核心是同进程还是 sidecar daemon）、协议（复用现有 RPC 还是新定义，事件流、审批往返、取消、会话列表、Work 管理、配置读写），与 TUI/headless 共用同一协议。画一个 ASCII 架构图。
## 界面与功能清单：布局（侧栏项目/会话/Work 列表、对话区、diff 审阅、文件树、终端、计划/todo 面板、后台任务、子 agent 视图、设置页），每项给 P0/P1/P2 和工作量。Kiana 的 Work/Agent 平台在 GUI 里怎么体现成卖点。
## 用户在 GUI 里怎么配置：模型与密钥、权限与沙箱、MCP、插件/扩展、记忆、快捷键；GUI 设置页与配置文件的关系（GUI 只是配置文件的编辑器，同一份配置在 TUI 和 GUI 都生效）。
## 分阶段落地：MVP（2–4 周能交付什么）、v1、v2，每阶段的验收标准。
## 风险与待确认项。
返回 5 行要点。`, { model: M, label: 'synth:desktop', phase: 'Synthesize' })

const [refsSummary, deskSummary] = await Promise.all([r1, r2])
return { refsSummary, deskSummary }
