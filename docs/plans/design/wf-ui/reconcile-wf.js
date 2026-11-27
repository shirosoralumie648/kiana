export const meta = {
  name: 'work-ui-reconcile-verify-report',
  description: 'Reconcile cross-doc conflicts in modules 30/31 and 00-OVERVIEW, independently verify citations in the v2 plans, write REPORT.md',
  phases: [
    { title: 'Reconcile', detail: 'lifecycle/overview sync, 31 parity-ID collision, 30/31 vocabulary' },
    { title: 'Verify', detail: 'independent path/citation sampling in 30/31/v2 plans' },
    { title: 'Report', detail: 'write /tmp/kplan/wf-ui/REPORT.md' },
  ],
}

const M = 'workbuddy/deepseek-v4.1-flash[1m]'
const WD = '/tmp/kplan/work-design'
const OUTD = '/tmp/kplan/wf-ui'
const PV2 = '/tmp/kplan/plan/v2'
const A30 = `${WD}/modules/30-tui-work-interaction.md`
const A31 = `${WD}/modules/31-desktop-work-interaction.md`
const CTX = `Kiana 是 Rust 的 agent 平台（/home/ctyun/code/kiana）。Work 模式设计在 ${WD}/00-OVERVIEW.md 与 modules/01..31。刚新增模块 30（TUI）与 31（Desktop），并把旧计划重写为 ${PV2}/*.v2.md。契约 ${OUTD}/ui-contract.md。硬约束：LocalSet 单线程、CancellationToken、kiana-json、不升级依赖、tauri 不进根 workspace。今天是 2026-11-27。只陈述核实过的内容；输出简体中文；大文件分段读写。`

const ISSUES_SCHEMA = {
  type: 'object',
  properties: {
    issues: { type: 'array', items: { type: 'object', properties: {
      file: { type: 'string' }, locator: { type: 'string' }, problem: { type: 'string' },
      evidence: { type: 'string' }, severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
      fixed: { type: 'boolean' },
    }, required: ['file', 'problem', 'evidence', 'severity', 'fixed'] } },
    summary: { type: 'string' },
  },
  required: ['issues', 'summary'],
}

phase('Reconcile')
const rec = await parallel([
  () => agent(`${CTX}
任务：修正 ${WD}/00-OVERVIEW.md 与权威模块的不一致（只改 00-OVERVIEW.md，用 Edit 分段改）。
1. Work 生命周期：读 ${WD}/modules/02-work-ledger.md 与 01-goal-contract.md 的权威定义（01 明确了 Active/Paused/Closed/Abandoned，Accepted 是验收事实不是终态），核对 00-OVERVIEW 中 P0-4 等条目与该定义是否矛盾；若有，按模块 01/02 修正概述并补一句指向 30/31 的完成状态表述，说明"生命周期状态"与"四层完成词汇（run_terminal/receipt/verdict/lifecycle）"不是同一个东西。
2. PM 动作集：概述里的 PM 动作与模块 05 的 10 个动作不一致（05 权威），同步 00-OVERVIEW。
3. 在 00-OVERVIEW 末尾追加「模块 30/31」一行，指向两份新模块。
只改不一致处，不重写全文。返回：改了哪些条目（≤150 字）。`, { label: 'rec:overview', phase: 'Reconcile', model: M }),
  () => agent(`${CTX}
任务：解决模块 31 与 30 的编号与术语冲突（只改 ${A31}）。
1. 编号冲突：${A30} §9 声明其对等表（P01–P18）是两端对等的唯一来源，${A31} §9 也用了 P01.. 但含义不同；且 31 §3 用 P1..P9 指代产品。改法：31 §3 的产品引用改为 PR1..PR9；31 §9 的对等表改名为「跨面差异表 X01..」，并增加一列映射到 30 的 P-ID（必要时合并或拆分行），开头注明"对等结论与 P-ID 以模块 30 §9 为唯一来源，本表只登记桌面端差异与理由"。
2. 术语：读 ${WD}/modules/02-work-ledger.md 的 Work 状态定义与 ${OUTD}/ui-contract.md §1；检查 31 全文的 Work 生命周期/完成状态是否与 30 和契约一致，不一致处修正。
3. 顺带核对 31 §12 的阶段映射（S1..S7）与 30 §11（S1..S6）的编号是否会被读者混淆；若混淆，在 31 开头加一句"本模块 S 编号仅指桌面端阶段"。
用 Edit 改，不整体重写。返回：改动清单（≤150 字）。`, { label: 'rec:module31', phase: 'Reconcile', model: M }),
  () => agent(`${CTX}
任务：核对模块 30 与 31 的跨文档一致性中"31 对账命名空间"问题（只改 ${A30} 中确属错误处，尽量少改）。读两份文档 §8（数据结构）与 §9（对等/交接）：检查客户端命名空间（TUI client kind、desktop client kind、local view_pin、focus lease token）命名与字段是否一致，消息键（messageKey）与 kiana-json 约定是否一致。不一致以 ${OUTD}/ui-contract.md §4 与模块 24 为准；契约未定的，选一个方案并同时在两份文档加注（另一份由并行代理改 31，你不要动 31）。
返回：发现与改动（≤150 字）。`, { label: 'rec:vocab', phase: 'Reconcile', model: M }),
])

phase('Verify')
const ver = (await parallel([
  () => agent(`${CTX}
任务：独立抽查 ${A30} 的本地引用与数字。用 grep 找出文中所有 reference_project/ 路径与 crates/ 路径（至少 25 个，抽样覆盖 §3、§8、§11），逐个 ls/Read 核实存在与行号内容相符；不存在的列出。另外抽查 3 个 arXiv/DOI 引用用 WebSearch 核对标题。返回 issues（file=被核查文件，locator=路径，fixed=false）。`, { label: 'verify:30', phase: 'Verify', schema: ISSUES_SCHEMA, model: M }),
  () => agent(`${CTX}
任务：独立抽查 ${A31} 的本地引用与数字。同上：至少 25 个 reference_project/ 与 crates/ 路径（覆盖 dots 资料、goose/qwen-code desktop、Tauri 相关），以及 3 个论文引用。不存在的列出。返回 issues，fixed=false。`, { label: 'verify:31', phase: 'Verify', schema: ISSUES_SCHEMA, model: M }),
  () => agent(`${CTX}
任务：核对 ${PV2}/*.v2.md 与模块 30/31 的协议命名一致性。用 grep 提取 WP21 v2 定义的命令/事件/快照字段名，再检查 WP15/WP22/WP23/WP24 v2 中出现的同类名称是否都在 WP21 中定义（列出未定义名）；检查是否残留旧 WorkGraph 中心交互（work.graph、accept/reject run）；抽查 15 个 crates/ 路径是否存在。返回 issues，fixed=false。`, { label: 'verify:plans', phase: 'Verify', schema: ISSUES_SCHEMA, model: M }),
  () => agent(`${CTX}
任务：契约覆盖抽查。读 ${OUTD}/ui-contract.md §1/§2/§3 的目录与 R 编号，从 ${A30} 与 ${A31} 中检查：每个 §1 对象是否在两份文档的"对象呈现总表"出现；每条 §3 硬规则是否至少在文档中被引用/实现（抽 30 条高优先级 R）。列出缺失。返回 issues，fixed=false。`, { label: 'verify:coverage', phase: 'Verify', schema: ISSUES_SCHEMA, model: M }),
])).filter(Boolean)
const issues = ver.flatMap(v => v.issues)
const realBlockers = issues.filter(i => i.severity === 'blocker' && !i.fixed)
log(`verify: ${issues.length} issues, ${realBlockers.length} unfixed blockers`)

await agent(`${CTX}
任务：修复已核实的引用错误（只改确属错误处，Edit 分段）。以下 issues（severity 不限，只处理 evidence 指向真实不存在的路径或明确的命名未定义；不要为凑数改正确内容）：
${JSON.stringify(issues.filter(i => i.severity !== 'minor'))}
涉及文件：${A30}、${A31}、${PV2}/*.v2.md。若某条无法确认，跳过并记录。
返回：已修/跳过清单（≤200 字）。`, { label: 'fix:verify', phase: 'Verify', model: M })

phase('Report')
await agent(`${CTX}
任务：写 ${OUTD}/REPORT.md。输入：${OUTD}/REPORT.agent.md（已有总报告草稿，开头有一段"结论："前言，把它改写成正式的「摘要」；正文保留并校对）、模块 30/31 最新版、${PV2} 下 5 份 v2、${OUTD}/audit-*.md、刚完成的核对结果：
${JSON.stringify(issues.map(i => ({ file: i.file, problem: i.problem, severity: i.severity, fixed: i.fixed })))}
结构：1 摘要；2 两份模块的设计决策一览（每条一句话）与线框清单；3 旧计划问题→v2 改动对照表；4 TUI/Desktop 对等与差异摘要；5 落地顺序与每阶段验收；6 本轮核对发现与处理；7 未解决风险；8 文件清单。用 Write 写，超过 4000 字符分段 Edit 追加。返回 ≤200 字。`, { label: 'report:final', phase: 'Report', model: M })

return { issues: issues.length, blockers: realBlockers.map(i => i.problem), report: `${OUTD}/REPORT.md` }
