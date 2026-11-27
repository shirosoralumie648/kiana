export const meta = {
  name: 'work-ui-fix-wire-blockers',
  description: 'Align modules 30/31 and WP15 v2 wire sketches with WP21 v2 protocol, verify the 6 blockers are closed',
  phases: [
    { title: 'Fix', detail: 'module 30, module 31, WP15 v2 AC08/AC20' },
    { title: 'Verify', detail: 're-check the 6 blockers against WP21 v2' },
    { title: 'Report', detail: 'append closure note to REPORT.md' },
  ],
}

const M = 'workbuddy/deepseek-v4.1-flash[1m]'
const WD = '/tmp/kplan/work-design/modules'
const OUTD = '/tmp/kplan/wf-ui'
const PV2 = '/tmp/kplan/plan/v2'
const A30 = `${WD}/30-tui-work-interaction.md`
const A31 = `${WD}/31-desktop-work-interaction.md`
const WP21 = `${PV2}/WP21-control-plane-protocol.v2.md`
const BLOCKERS = [
  'foreground.snapshot 把 focus 定义为可为 null，并给 work_views[] 元素列出 header/focus/pending/source_version 等 WP21 未定义字段，且快照缺顶层 incomplete；WP21 §6.5/§6.5.1 规定 focus 必填 FocusResolution 对象（None 的唯一合法形状是 {"resolution":"none"}），work_views 元素固定 11 字段 WorkForegroundView。',
  '结构化 UiError 固定 7 字段 code/messageKey/messageArgs/retryable/traceId/actions[]/severity，含 camelCase 与协议外字段；WP21 §6.12 的唯一 UiError schema 是 8 个 snake_case 字段，且 §3.1.1 第 209 行明确作废该段，actions[]/severity 只能是 message_key 驱动的客户端渲染映射。',
  'W2 在定义 wire 快照/增量时使用 camelCase 字段 schemaVersion/sessionId/watermarkSeq/inboxCounts/workViews/fromSeq/toSeq，违反 WP21 §6.2「协议层所有字段名一律 snake_case」；workViews 未声明元素类型，而 WP21 §6.5.1 要求 wire 侧必须是 Vec<WorkForegroundView>，WorkTimelineView 不得作元素，WorkbenchView 仅 UI 且应改名 workbenchView。',
  '首行握手写成 hello {v, client, capabilities, lastSeq, token}：缺 protocol/protocol_schema/features，把响应侧的 capabilities 和未定义的 lastSeq 放进请求；版本不支持使用 unsupported_version，错误码列表全为小写裸名。WP21 §6.3 的 hello 请求固定为 protocol/protocol_schema/client{purpose,locale}/features/token，min>3 返回 E_PROTOCOL_VERSION，错误注册表为 E_*。',
  'AC08 要求 ReturnView 显示「离开期间新增回执数/收件箱未读数、预算变化、事实过期数、since you left 摘要」，并按「错误六字段」验收；WP21 §6.7 第 513 行禁止 ReturnView 出现 unread_count/receipt_count/stale_count/budget_delta/since_you_left 等计数与摘要，§6.12 要求 UiError 8 字段，§3.1.1 第 208 行已明示该 AC 必须改写。',
  '桌面端 TS 把 workViews 声明为 WorkTimelineView[]，并在本地手写 ForegroundSnapshot；WP21 §6.5.1 第 438/440 行规定 WorkTimelineView 只用于模块 03 的折叠时间线、不得作为 work_views[] 元素，wire 元素的唯一类型是 WorkForegroundView，TS 类型应由 Rust wire 类型生成。',
]
const CTX = `Kiana 是 Rust 的 agent 平台（/home/ctyun/code/kiana）。Work 交互设计：${A30}（TUI）、${A31}（Desktop）；协议计划 ${WP21}；契约 ${OUTD}/ui-contract.md。硬约束：LocalSet、CancellationToken、kiana-json、不升级依赖、tauri 不进根 workspace。今天 2026-11-27。只写核实过的内容，简体中文，分段读写。`

const FIX_SCHEMA = {
  type: 'object',
  properties: {
    done: { type: 'array', items: { type: 'string' } },
    skipped: { type: 'array', items: { type: 'string' } },
    sections: { type: 'array', items: { type: 'string' } },
  },
  required: ['done', 'skipped', 'sections'],
}
const VERIFY_SCHEMA = {
  type: 'object',
  properties: {
    checks: { type: 'array', items: { type: 'object', properties: {
      blocker: { type: 'string' }, resolved: { type: 'boolean' }, residual: { type: 'string' },
    }, required: ['blocker', 'resolved', 'residual'] } },
    newIssues: { type: 'array', items: { type: 'string' } },
  },
  required: ['checks', 'newIssues'],
}

phase('Fix')
const fix = await parallel([
  () => agent(`${CTX}
任务：修正 ${A30} 中与 ${WP21} 冲突的协议段落（§8.1、§8.3、§8.4 及正文引用处）。
先完整读 WP21 v2 的 §6.2（snake_case）、§6.3（hello）、§6.5/§6.5.1（ForegroundSnapshot、WorkForegroundView 11 字段、workbenchView 仅 UI）、§6.7（ReturnView 禁止计数/摘要）、§6.12（UiError 8 字段）、§3.1.1（作废声明）。
规则：模块不另定义 wire schema，改为引用 WP21 的类型名与字段；把任何 camelCase wire 字段改成 snake_case；删除/改写与 WP21 冲突的 schema 表，保留 UI 侧 view model（可另起名字如 Ui*View，标注"仅 UI，不上线"）；hello 一节按 §6.3 写，错误码统一 E_*；ReturnView 段删除计数与 since-you-left 摘要，改为契约四段（回执/义务/环境差异/未决事实）。
要修的具体 blocker：
${JSON.stringify(BLOCKERS.slice(0, 5))}
用 Edit 分段改，不整体重写。返回 done/skipped/sections。`, { label: 'fix:30', phase: 'Fix', schema: FIX_SCHEMA, model: M }),
  () => agent(`${CTX}
任务：修正 ${A31} 中与 ${WP21} 冲突的协议段落（§8、§9、TS 类型段及正文引用处）。
必读 ${WP21} 的 §6.2、§6.3、§6.5/§6.5.1、§6.7、§6.12、§3.1.1。
要求：TS 不得手写 ForegroundSnapshot/workViews 类型，改为"由 Rust wire 类型生成（ts-rs 或手抄唯一来源在 WP21 §6.5）"；work_views 元素必须是 WorkForegroundView（11 字段），WorkTimelineView 只用于折叠时间线；camelCase 一律改 snake_case（wire 层）；hello 按 §6.3；UiError 8 字段 snake_case，actions/severity 作为 message_key 驱动的客户端渲染映射，不当 wire 字段。
要修的具体 blocker：
${JSON.stringify(BLOCKERS)}
用 Edit 分段改。返回 done/skipped/sections。`, { label: 'fix:31', phase: 'Fix', schema: FIX_SCHEMA, model: M }),
  () => agent(`${CTX}
任务：修正 ${PV2}/WP15-commands-tui.v2.md 的 AC08（以及文中同类问题），使其与 ${WP21} 一致。
读 WP21 §3.1.1（第 208 行作废声明）、§6.7（ReturnView 禁止 unread_count/receipt_count/stale_count/budget_delta/since_you_left）、§6.12（UiError 8 字段）。
改写 AC08：ReturnView 只显示契约四段（回执 receipt_id / 未完成义务 / 环境差异 / 未决事实），验收断言零模型调用、字段级一致、无计数与摘要；错误断言改为 UiError 8 字段。检查 AC20/AC22 等是否也有 camelCase/七字段/旧命令名问题，一并改。
用 Edit 分段改。返回 done/skipped/sections。`, { label: 'fix:wp15', phase: 'Fix', schema: FIX_SCHEMA, model: M }),
])

phase('Verify')
const v = await agent(`${CTX}
任务：独立复核 6 个 blocker 是否已在 ${A30}、${A31}、${PV2}/WP15-commands-tui.v2.md 中关闭。逐条对照 ${WP21} 的对应小节（§6.2/6.3/6.5/6.5.1/6.7/6.12/3.1.1），打开被改文件核实。blockers：
${JSON.stringify(BLOCKERS)}
同时检查改动是否引入新矛盾（例如模块引用了 WP21 不存在的类型名）。返回 checks + newIssues。`, { label: 'verify:blockers', phase: 'Verify', schema: VERIFY_SCHEMA, model: M })
log(`blockers resolved: ${v.checks.filter(c => c.resolved).length}/${v.checks.length}, new: ${v.newIssues.length}`)

phase('Report')
await agent(`${CTX}
任务：把本轮结果追加到 ${OUTD}/REPORT.md 末尾，新增「§8 协议对齐（第二轮核对）」：列出 6 个 blocker、各自修在哪个文件哪一节、复核结果 ${JSON.stringify(v)}，以及仍未解决项。若 REPORT.md 不存在，先读 ${OUTD}/REPORT.agent.md 并据此生成 REPORT.md 再加 §8。用 Edit 追加。返回 ≤100 字。`, { label: 'report:append', phase: 'Report', model: M })

return { fix: fix.filter(Boolean).map(f => ({ done: f.done.length, skipped: f.skipped.length })), verify: v }
