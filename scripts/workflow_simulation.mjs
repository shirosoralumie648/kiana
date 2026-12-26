// Runs the scripts in .claude/workflows with made-up agents, so that the order of work, the limits and the ways out
// are checked without a model. Started by scripts/test_check_claude_workflows.py.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

const AsyncFunction = (async () => {}).constructor
const forbidden = name => () => { throw new Error(`${name} is not available in a workflow`) }

function check(value, schema, at = 'answer') {
  if (schema.enum) return assert.ok(schema.enum.includes(value), `${at} is ${value}`)
  if (schema.type === 'array') {
    assert.ok(Array.isArray(value), `${at} is not a list`)
    return value.forEach((item, i) => check(item, schema.items, `${at}[${i}]`))
  }
  if (schema.type !== 'object') return assert.equal(typeof value, schema.type === 'integer' ? 'number' : schema.type, at)
  for (const key of schema.required) assert.ok(key in value, `${at} has no ${key}`)
  for (const [key, item] of Object.entries(value)) {
    assert.ok(schema.properties[key], `${at}.${key} is not in the schema`)
    check(item, schema.properties[key], `${at}.${key}`)
  }
}

/** Run a workflow. `reply(call)` makes up each agent's answer; `calls` keeps what was asked, with start and end. */
async function run(name, args, reply) {
  const source = readFileSync(new URL(`../.claude/workflows/${name}.js`, import.meta.url), 'utf8')
  assert.ok(source.startsWith('export const meta = {'), 'meta comes first')
  const meta = new Function(`return ${source.slice(source.indexOf('{'), source.indexOf('\n}\n') + 2)}`)()
  assert.equal(meta.name, name)
  const titles = meta.phases.map(p => p.title)
  const calls = []
  let clock = 0
  const agent = async (prompt, opts = {}) => {
    const call = { prompt, label: opts.label, phase: opts.phase, start: clock++ }
    calls.push(call)
    if (opts.phase) assert.ok(titles.includes(opts.phase), `phase ${opts.phase} is not in meta`)
    assert.doesNotMatch(prompt, /undefined|\[object Object\]|NaN/, `${opts.label} has a hole in its prompt`)
    await new Promise(done => setTimeout(done, call.label.length % 4))  // Finish in a different order than started.
    const answer = await reply(call)
    call.end = clock++
    if (answer && opts.schema) check(answer, opts.schema, opts.label)
    return answer
  }
  const parallel = jobs => Promise.all(jobs.map(job => Promise.resolve().then(job).catch(() => null)))
  const pipeline = (items, ...stages) => Promise.all(items.map(async (item, i) => {
    try {
      let value = item
      for (const stage of stages) value = await stage(value, item, i)
      return value
    } catch { return null }
  }))
  const body = new AsyncFunction('agent', 'parallel', 'pipeline', 'phase', 'log', 'args', 'Date', 'Math', 'process',
    source.replace('export const meta', 'const meta'))
  const math = Object.create(Math, { random: { value: forbidden('Math.random') } })
  const log = message => assert.equal(typeof message, 'string')
  const phase = title => assert.ok(titles.includes(title), `phase ${title} is not in meta`)
  const result = await body(agent, parallel, pipeline, phase, log, args, { now: forbidden('Date.now') }, math, undefined)
  return { result, calls, labels: calls.map(c => c.label), of: pattern => calls.filter(c => pattern.test(c.label)) }
}

const overlaps = calls => {
  const sorted = [...calls].sort((a, b) => a.start - b.start)
  return sorted.some((call, i) => i && call.start < sorted[i - 1].end)
}
const issueOf = label => Number(/#(\d+)/.exec(label)?.[1])
const problem = title => ({ title, where: 'a.rs:1', scenario: 'x' })

/** Answers for a batch where everything goes well, unless `change` gives another answer. */
const batch = ({ lanes = 2, files = n => [`file-${n}.rs`], change = () => undefined } = {}) => call => {
  const other = change(call)
  if (other !== undefined) return other
  const { label } = call
  if (label === '准备批次目录') return { ok: true, root: '/repo', head: 'abc', lanes }
  if (/产品说明$/.test(label)) return { state: 'go', why: '好', visible: true, story: '按一下就撤回', acceptance: ['看得到撤回了什么'] }
  if (/定方案$/.test(label)) return { state: 'go', why: '好', plan: '改', acceptance: ['能用'], files: files(issueOf(label)), after: [] }
  if (/^写 #/.test(label)) return { summary: '写好了' }
  if (/反驳/.test(label)) return { verdicts: [] }
  if (/用真程序试$/.test(label)) return { problems: [], ran: ['cargo test，3 通过'], proof: '去掉那行，a 失败', notTried: ['macOS'] }
  if (/ 修第 /.test(label)) return { refused: [] }
  if (/^收 #/.test(label)) return { state: 'landed', commit: 'c1' }
  if (label === '收尾') return { ok: true, head: 'def', title: '标题', body: '正文' }
  if (/毛病$|产品验收$/.test(label) || / \d$/.test(label)) return { problems: [] }
  return '查到的事实'
}

test('a batch lands every issue, one lane each, and joins them one at a time', async () => {
  const { result, of, calls } = await run('kiana-batch', { issues: [1, 2, 3, 3], branch: 'fix/x' }, batch())
  assert.deepEqual(result.landed.map(r => r.issue).sort(), [1, 2, 3])
  assert.equal(result.pr.ok, true)
  assert.equal(overlaps(of(/^收 #/)), false)
  for (const n of [1, 2, 3]) {
    assert.equal(of(new RegExp(`^#${n} 做全了没有 `)).length, 2, 'two clean rounds')
    const tried = of(new RegExp(`^#${n} 用真程序试`))[0]
    assert.ok(tried.end < of(new RegExp(`^收 #${n}$`))[0].start, 'the real program runs before it lands')
  }
  const dirs = of(/^写 #/).map(c => /lane-\d/.exec(c.prompt)[0])
  assert.deepEqual([...new Set(dirs)].sort(), ['lane-1', 'lane-2'])
  const last = calls.findIndex(c => c.label === '收尾')
  assert.equal(last, calls.length - 1)
  assert.match(calls[last].prompt, /去掉那行，a 失败/)
  for (const write of of(/^写 #/)) assert.match(write.prompt, /rules_for\.py/, 'builder runs rules_for.py before coding')
})

test('issues that touch the same file wait for each other', async () => {
  for (const [first, second, apart] of [['src/a.rs', 'src/a.rs', true], ['src/undo/', 'src/undo/a.rs', true], ['src/undo/a.rs', 'src/undo/**', true], ['src/undo', 'src/undone.rs', false]]) {
    const { result, of } = await run('kiana-batch', { issues: [1, 2, 3], branch: 'fix/x' }, batch({ lanes: 3, files: n => [[first, second, 'own.rs'][n - 1]] }))
    assert.equal(result.landed.length, 3)
    const [one, two] = [1, 2].map(n => ({ start: of(new RegExp(`^写 #${n}$`))[0].start, end: of(new RegExp(`^收 #${n}$`))[0].end }))
    assert.equal(overlaps([one, two]), !apart, `${first} and ${second}`)
  }
})

test('an issue waits for the one it needs, and a circle does not hang', async () => {
  const needs = after => batch({ change: ({ label }) => /定方案$/.test(label)
    ? { state: 'go', why: '好', plan: '改', acceptance: ['能用'], files: [`${issueOf(label)}.rs`], after: after[issueOf(label)] } : undefined })
  const chain = await run('kiana-batch', { issues: [1, 2], branch: 'fix/x' }, needs({ 1: [2], 2: [] }))
  assert.ok(chain.of(/^收 #2$/)[0].end < chain.of(/^写 #1$/)[0].start)
  const circle = await run('kiana-batch', { issues: [1, 2], branch: 'fix/x' }, needs({ 1: [2], 2: [1] }))
  assert.equal(circle.result.landed.length, 2)
})

test('a confirmed problem is fixed and needs two clean rounds again', async () => {
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 对不对 2' ? { problems: [problem('会崩')] } : undefined),
  }))
  assert.equal(of(/^#1 修第 2 轮$/).length, 1)
  assert.match(of(/^#1 修第 2 轮$/)[0].prompt, /会崩/)
  assert.equal(result.landed[0].rounds, 4)
})

test('a problem the panel refutes is not fixed, and one that was there before becomes a new issue', async () => {
  const votes = key => ({ verdicts: [{ id: 1, refuted: false, outside: false, why: '不成立', [key]: true }] })
  for (const [key, extra] of [['refuted', 0], ['outside', 1]]) {
    const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
      change: ({ label }) => (label === '#1 对不对 1' ? { problems: [problem('可疑')] } : /^#1 反驳 [12]$/.test(label) ? votes(key) : undefined),
    }))
    assert.equal(of(/ 修第 /).length, 0)
    assert.equal(result.newIssues.length, extra)
    assert.match(of(/^#1 对不对 2$/)[0].prompt, /可疑/, 'the next round is told')
  }
})

test('one vote is not enough to drop a problem', async () => {
  const { of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 对不对 1' ? { problems: [problem('可疑')] }
      : label === '#1 反驳 1' ? { verdicts: [{ id: 1, refuted: true, outside: false, why: '不成立' }] } : undefined),
  }))
  assert.equal(of(/ 修第 /).length, 1)
})

test('a problem found with the real program goes back to a fix and a full review', async () => {
  let tries = 0
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 用真程序试' && !tries++
      ? { problems: [problem('打不开')], ran: [], proof: '', notTried: [] } : undefined),
  }))
  assert.equal(of(/^#1 修第 2 轮$/).length, 1)
  assert.equal(result.landed[0].rounds, 4)
})

test('the product manager says what the user will see first, and nothing lands before it works for the user', async () => {
  let visits = 0
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 产品验收' && !visits++ ? { problems: [problem('不知道撤回了什么')] } : undefined),
  }))
  const [asked] = of(/^#1 产品说明$/)
  for (const draft of of(/^#1 方案：/)) {
    assert.ok(asked.end < draft.start)
    assert.match(draft.prompt, /按一下就撤回/)
  }
  const tried = of(/^#1 用真程序试$/), accepted = of(/^#1 产品验收$/)
  assert.deepEqual([tried.length, accepted.length], [2, 2])
  assert.ok(tried[0].end < accepted[0].start, 'never two programs in one folder')
  assert.match(accepted[0].prompt, /按一下就撤回/)
  assert.match(of(/^#1 修第 2 轮$/)[0].prompt, /不知道撤回了什么/)
  assert.ok(accepted[1].end < of(/^收 #1$/)[0].start)
  assert.equal(result.landed[0].rounds, 4)
  assert.equal(of(/^整批 产品验收$/).length, 1)
})

test('the product manager can send an issue to the user, and stays out of work that nobody sees', async () => {
  const brief = more => ({ state: 'go', why: '好', visible: true, story: '说明', acceptance: [], ...more })
  const { result, of } = await run('kiana-batch', { issues: [1, 2], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 产品说明' ? brief({ state: 'ask', why: '多一个入口更乱' }) : label === '#2 产品说明' ? brief({ visible: false }) : undefined),
  }))
  assert.deepEqual(result.needsUser.map(r => r.why), ['多一个入口更乱'])
  assert.equal(of(/^#1 方案/).length, 0)
  assert.deepEqual(result.landed.map(r => r.issue), [2])
  assert.equal(of(/^#2 产品验收$/).length, 0)
})

test('a reviewer who never answers stops the issue instead of passing it', async () => {
  const { result, of } = await run('kiana-batch', { issues: [1, 2], branch: 'fix/x' }, batch({
    change: ({ label }) => (/^#1 数据和安全/.test(label) ? null : undefined),
  }))
  assert.deepEqual(result.unfinished.map(r => r.issue), [1])
  assert.deepEqual(result.landed.map(r => r.issue), [2])
  assert.equal(of(/^收 #1$/).length, 0)
})

test('an issue that is never clean ends as unfinished', async () => {
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (/^#1 对不对/.test(label) ? { problems: [problem('还有')] } : undefined),
  }))
  assert.equal(of(/^#1 对不对/).length, 8)
  assert.equal(result.unfinished.length, 1)
  assert.equal(result.pr.ok, false)
})

test('questions for the user and finished work are reported, not built', async () => {
  const { result, of } = await run('kiana-batch', { issues: [1, 2, 3], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 定方案' ? { state: 'ask', why: '要不要花钱' }
      : label === '#2 定方案' ? { state: 'done', why: 'a.rs:1' } : label === '写 #3' ? { summary: '', question: '删不删' } : undefined),
  }))
  assert.deepEqual(result.needsUser.map(r => r.why).sort(), ['删不删', '要不要花钱'])
  assert.deepEqual(result.alreadyDone.map(r => r.issue), [2])
  assert.equal(of(/^写 #[12]$/).length, 0)
  assert.equal(of(/^收/).length, 0)
})

test('what is found along the way comes back as new issues', async () => {
  const { result } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 定方案' ? { state: 'go', why: '好', plan: '改', acceptance: ['能用'], files: ['a.rs'], after: [], newIssues: [problem('布尔太多')] }
      : label === '写 #1' ? { summary: '写好了', newIssues: [problem('旧标记')] } : undefined),
  }))
  assert.deepEqual(result.newIssues.map(p => p.title), ['布尔太多', '旧标记'])
})

test('only the agent that owns a directory may build; the many that run at once only read', async () => {
  const { calls } = await run('kiana-batch', { issues: [1, 2], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 对不对 1' ? { problems: [problem('会崩')] } : undefined),
  }))
  const builds = /^准备|^写 #|用真程序试$| 修第 |^收 #|^收尾$/
  for (const { label, prompt } of calls) assert.equal(prompt.includes('不编译仓库'), !builds.test(label), label)
})

test('a fix that needs a decision goes to the user instead of being guessed', async () => {
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '#1 对不对 1' ? { problems: [problem('会崩')] } : / 修第 /.test(label) ? { refused: [], question: '删旧数据吗' } : undefined),
  }))
  assert.deepEqual(result.needsUser.map(r => r.why), ['删旧数据吗'])
  assert.equal(of(/ 修第 /).length, 1)
})

test('code that changes while joining is reviewed again before it lands', async () => {
  let joins = 0
  const { result, of } = await run('kiana-batch', { issues: [1], branch: 'fix/x' }, batch({
    change: ({ label }) => (label === '收 #1' && !joins++ ? { state: 'recheck', changed: '合了冲突' } : undefined),
  }))
  assert.equal(of(/^#1 用真程序试$/).length, 2)
  assert.equal(result.landed.length, 1)
})

test('a run that starts again skips what has landed', async () => {
  const { result, of } = await run('kiana-batch', '{"issues": [1, 2], "branch": "fix/x"}', batch({
    change: ({ label }) => (label === '准备批次目录' ? { ok: true, root: '/repo', head: 'abc', lanes: 1, landed: [1] } : undefined),
  }))
  assert.equal(of(/#1/).length, 0)
  assert.equal(result.landed.length, 2)
})

test('a batch does not start with bad input or an unclean folder', async () => {
  const none = () => assert.fail('no agent should start')
  await assert.rejects(run('kiana-batch', undefined, none), /参数/)
  await assert.rejects(run('kiana-batch', { issues: Array.from({ length: 11 }, (_, i) => i + 1), branch: 'fix/x' }, none), /最多 10 条/)
  await assert.rejects(run('kiana-batch', { issues: [1], branch: 'fix/x' }, () => ({ ok: false, problem: '有没提交的改动', root: '/repo', head: '', lanes: 1 })), /没提交/)
})

const opened = (...rows) => ({ total: rows.length, doing: [], issues: rows.map(([number, ...labels]) => ({ number, labels })) })
const verdict = (number, state = 'do') => ({ number, state, why: '理由', theme: '撤销', files: [], after: [], size: '小' })
const nothing = { first: [], drop: [] }
const group = label => label.prompt.match(/这几条 issue：([\d、]+)/)[1].split('、').map(Number)

test('triage gives every issue one place, whatever the planner forgets or repeats', async () => {
  const rows = Array.from({ length: 30 }, (_, i) => [i + 1, i % 2 ? 'priority/P1' : 'priority/P0'])
  const { result } = await run('kiana-triage', undefined, call => {
    if (call.label === '读取 issue') return { ...opened(...rows, [90, 'research'], [91, 'epic'], [92]), doing: [92] }
    if (call.phase === '产品经理') return nothing
    if (call.label === '排批次') return { batches: [{ branch: 'fix/a', about: '甲', issues: rows.slice(0, 20).map(r => r[0]) }, { branch: 'fix/a', about: '乙', issues: [1, 21, 999] }] }
    return { verdicts: group(call).map(n => verdict(n)) }
  })
  assert.deepEqual(result.batches.flatMap(b => b.issues).sort((a, b) => a - b), rows.map(r => r[0]))
  assert.ok(result.batches.every(b => b.issues.length <= 8 && b.issues.length))
  assert.equal(new Set(result.batches.map(b => b.branch)).size, result.batches.length)
  assert.deepEqual([result.later, result.doing], [[90, 91], [92]])
})

test('triage keeps an issue when nobody confirms that it is finished', async () => {
  for (const [review, expected] of [[{ wrong: [] }, 1], [{ wrong: [{ number: 1, why: '界面没有入口' }] }, 0], [null, 0]]) {
    const { result } = await run('kiana-triage', { issues: [1] }, call => {
      if (call.label === '读取 issue') return opened([1], [2])
      if (call.phase === '产品经理') return nothing
      if (call.label === '排批次') return { batches: [] }
      return call.phase === '反驳' ? review : { verdicts: [verdict(1, 'done')] }
    })
    assert.equal(result.alreadyDone.length, expected)
    assert.deepEqual(result.batches.flatMap(b => b.issues), expected ? [] : [1])
  }
})

test('triage looks again at issues without a verdict and names those it never read', async () => {
  const { result, of } = await run('kiana-triage', undefined, call => {
    if (call.label === '读取 issue') return opened([1], [2])
    if (call.phase === '产品经理') return nothing
    if (call.label === '排批次') return { batches: [{ branch: 'fix/a', about: '甲', issues: [1] }] }
    return { verdicts: [verdict(1), verdict(77)] }
  })
  assert.equal(of(/^看 #/).length, 3)
  assert.deepEqual(result.unread, [2])
  await assert.rejects(run('kiana-triage', undefined, () => ({ ...opened([1]), total: 2 })), /应该有 2 条/)
})

test('triage puts what users feel first, and only the user can drop an issue', async () => {
  const issues = [[1, 'priority/P0'], [2, 'priority/P1'], [3, 'priority/P1'], [4, 'priority/P2'], [5, 'priority/P2']]
  const drop = [1, 2, 3, 4, 77].map(number => ({ number, why: '用不上' }))
  const go = review => run('kiana-triage', undefined, call => {
    if (call.label === '读取 issue') return opened(...issues)
    if (call.phase === '产品经理') return { first: [{ number: 4, path: 'U3 第 1 步', better: '一步退回' }], drop }
    if (call.label === '替用户说话') return review
    if (call.label === '排批次') return { batches: [] }
    return { verdicts: group(call).map(n => verdict(n)) }
  })
  const { result, of } = await go({ wrong: [{ number: 3, why: '有人在用' }] })
  assert.deepEqual(result.suggestDrop.map(d => d.number), [2], 'not P0, not what users need, not what was contested')
  assert.deepEqual(result.batches.flatMap(b => b.issues), [1, 3, 4, 5])
  assert.match(of(/^排批次$/)[0].prompt, /"useful":\{"rank":1,"path":"U3 第 1 步"/)
  const alone = await go(null)
  assert.deepEqual(alone.result.suggestDrop, [])
  assert.equal(alone.result.batches.flatMap(b => b.issues).length, 5)
})

test('triage goes on without the product manager', async () => {
  const { result } = await run('kiana-triage', undefined, call => {
    if (call.label === '读取 issue') return opened([1])
    if (call.label === '排批次') return { batches: [] }
    return call.phase === '产品经理' ? null : { verdicts: [verdict(1)] }
  })
  assert.deepEqual(result.batches.flatMap(b => b.issues), [1])
})

const road = id => ({ id, who: '写代码的人', goal: '退回去', finished: '文件回来了', target: '2 步' })
const trip = (fewest, more) => ({ done: true, steps: Array(30).fill('按一下'), fewest, waits: [], words: [], stops: [], source: '真的用过', ...more })
const wish = title => ({ title, path: 'U1 第 2 步', evidence: '原文', better: '一步', issues: [] })
const trial = (change = () => undefined) => call => {
  const other = change(call)
  if (other !== undefined) return other
  if (call.label === '编出最新的程序') return { ok: true, directory: '/repo', binary: '/repo/kiana', commit: 'abc', paths: [road('U1'), road('U2')] }
  if (call.label === '定先改什么') return { summary: '还行', top: [wish('甲'), wish('乙'), wish('丙')], cut: [{ what: '旧入口', why: '重复', losers: '没有' }], keep: ['启动快'] }
  return call.phase === '核对' ? { stands: true, why: '看到了' } : trip(3)
}

test('a trial walks every road with three people and counts by itself', async () => {
  const { result, of } = await run('kiana-product', undefined, trial(({ label }) =>
    label === 'U1 第一次用' ? trip(9, { waits: [{ what: '启动', seconds: 2.5 }, { what: '打开', seconds: 1 }], words: ['off'], stops: [{ where: '1', saw: 'a', wanted: 'b' }] })
      : label === 'U1 用同类产品' ? trip(4) : label === 'U2 用同类产品' ? trip(-1, { done: false }) : label === 'U1 出点岔子' ? trip(9, { done: false }) : undefined))
  assert.equal(of(/^U\d /).length, 6)
  assert.deepEqual(result.scores[0], { id: 'U1', goal: '退回去', target: '2 步', done: false, steps: 9, bestElsewhere: 4, longestWait: 2.5, unknownWords: 1, stops: 1 })
  assert.deepEqual([result.scores[1].done, result.scores[1].bestElsewhere], [true, -1])
  assert.match(of(/^U1 第一次用$/)[0].prompt, /目标：2 步/)
  assert.match(of(/^定先改什么$/)[0].prompt, /"steps":9,"bestElsewhere":4/)
  assert.deepEqual([result.top.length, result.cut.length, result.unwalked, result.unchecked], [3, 1, [], []])
  const one = await run('kiana-product', { paths: ['U2'] }, trial())
  assert.deepEqual(one.result.scores.map(s => s.id), ['U2'])
  await assert.rejects(run('kiana-product', { paths: ['X'] }, trial()), /U1、U2/)
})

test('a trial never counts a missing answer as good', async () => {
  const { result } = await run('kiana-product', undefined, trial(({ label }) =>
    label === 'U1 第一次用' || label === 'U2 用同类产品' || label === '核对：乙' ? null
      : label === '核对：丙' || label === '核对：旧入口' ? { stands: false, why: '有人在用' } : undefined))
  const [one, two] = result.scores
  assert.deepEqual([one.done, one.steps, one.unknownWords, two.bestElsewhere], [false, -1, -1, -1])
  assert.deepEqual(result.unwalked, ['U1 第一次用', 'U2 用同类产品'])
  assert.deepEqual(result.top.map(t => t.title), ['甲'])
  assert.deepEqual(result.cut, [])
  assert.deepEqual(result.unchecked.map(t => t.title), ['乙'])
  assert.equal(result.refuted.length, 2)
  await assert.rejects(run('kiana-product', undefined, trial(({ label }) => (label === '定先改什么' ? null : undefined))), /没有结果/)
})

const polish = (answer, judge = () => ({ verdicts: [] })) => call =>
  call.label === '编出最新的程序' ? { ok: true, directory: '/repo', binary: '/repo/kiana', commit: 'abc' }
    : call.phase === '反驳' ? judge(call) : { problems: answer(call) }
const report = title => ({ title, steps: '打开', saw: '空白', expected: '有内容', severity: 'P1' })

test('polish ends after two quiet rounds and keeps what the panel could not refute', async () => {
  const { result, of } = await run('kiana-polish', { areas: ['聊天', '撤销'] }, polish(
    ({ label }) => (label === '聊天 1' ? [report('真的'), report('假的')] : []),
    () => ({ verdicts: [{ id: 2, refuted: true, why: '做不出来' }] })))
  assert.deepEqual(result.problems.map(p => p.title), ['真的'])
  assert.equal(result.finished, true)
  assert.equal(of(/^聊天 /).length, 3)
  assert.match(of(/^撤销 2$/)[0].prompt, /假的/)
})

test('polish is not finished while a part gives no result', async () => {
  const { result } = await run('kiana-polish', { areas: ['聊天', '撤销'], rounds: 3 }, call =>
    /^撤销/.test(call.label) ? null : polish(() => [])(call))
  assert.equal(result.finished, false)
  const refuted = await run('kiana-polish', { areas: ['聊天', '撤销'], rounds: 3 }, call =>
    /^撤销/.test(call.label) ? null : polish(() => [report('假的')], () => ({ verdicts: [{ id: 1, refuted: true, why: '做不出来' }] }))(call))
  assert.equal(refuted.result.finished, false)
  const short = await run('kiana-polish', { areas: ['聊天'], rounds: 1 }, polish(() => [report('甲')], ({ label }) => (label === '反驳 1.1' ? null : { verdicts: [] })))
  assert.deepEqual([short.result.problems.length, short.result.unchecked.length], [0, 1])
})
