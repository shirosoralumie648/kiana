// Render server-owned snapshots as text. The review sheet holds a copy of
// an exact action. Reordering, revocation or a new Ask cannot retarget it.
'use strict';

function approvalSummary(card) {
  const raw = String(card?.summary ?? '');
  let parsed = null;
  try { parsed = JSON.parse(raw); } catch {}
  if (!parsed || typeof parsed !== 'object') parsed = null;
  const hidden = card?.allowOnce === false || /^参数已隐藏或过长/u.test(raw);
  return {raw, parsed, hidden};
}
function approvalImpact(card, task) {
  const parsed = approvalSummary(card).parsed;
  const args = parsed && !Array.isArray(parsed) ? parsed : {};
  const files = [];
  for (const key of ['file_path', 'path', 'filePath']) {
    const value = args[key];
    if (typeof value === 'string' && value && !files.includes(value)) files.push(value);
  }
  const urls = [];
  for (const key of ['url', 'urls']) {
    const value = args[key];
    if (typeof value === 'string' && value) urls.push(value);
    else if (Array.isArray(value)) for (const item of value) if (typeof item === 'string' && item) urls.push(item);
  }
  const command = typeof args.command === 'string' ? args.command : '';
  const kind = files.length ? 'write' : command ? 'command' : urls.length ? 'network' : 'other';
  const host = value => {
    const match = /^[a-z][a-z0-9+.-]*:\/\/([^/?#]+)/iu.exec(value);
    return match ? match[1] : value.split('/')[0];
  };
  const whatItDoes = files.length ? pmText("修改 ","Modify ")+files[0] :
    command ? pmText("运行命令","Run a command") :
    urls.length ? pmText("访问 ","Visit ")+host(urls[0]) : (card.tool || '');
  const why = (card.reason && String(card.reason).trim()) ? card.reason :
    (task?.objective && String(task.objective).trim()) ? task.objective :
    pmText("执行设备请求这项权限","The executor requests this permission");
  return {files, urls, command, kind, whatItDoes, why};
}
const riskRank = {low: 0, medium: 1, high: 2};
function approvalRisk(card, task) {
  const reasons = [];
  let level = 'low';
  const add = (next, text) => {
    reasons.push(text);
    if (riskRank[next] > riskRank[level]) level = next;
  };
  if (card?.allowOnce === false) add('high', pmText("参数已隐藏或过长，只能拒绝","Parameters hidden or too long — deny only"));
  if (card?.allowTicket === false) add('high', pmText("危险操作，只能允许一次","Dangerous action — allow once only"));
  if (task?.network || task?.access === 'execute') add('high', pmText("联网/执行","Network or commands"));
  else if (task?.access === 'write') add('medium', pmText("写入文件","Writes a file"));
  if (!reasons.length) reasons.push(pmText("只读","Read-only"));
  return {level, text: reasons[0], reasons};
}
function highRisk(card, task) { return approvalRisk(card, task).level === 'high'; }
function firstText(...values) {
  for (const value of values) if (typeof value === 'string') return value;
  return null;
}
function diffSummary(card) {
  const summary = approvalSummary(card);
  const args = summary.parsed && !Array.isArray(summary.parsed) ? summary.parsed : {};
  const path = firstText(args.file_path, args.path, args.filePath) || '';
  const nextText = firstText(args.content, args.new_string, args.newText);
  const prevText = firstText(args.old_string, args.oldText);
  if (summary.hidden || (nextText === null && prevText === null)) {
    return {path, added: 0, removed: 0, addedChars: 0, removedChars: 0, preview: [], full: '', available: false,
      note: pmText("设备只发送了参数摘要，无法生成完整 diff","The device sent only a parameter summary; no full diff is available.")};
  }
  const next = nextText ?? '';
  const prev = prevText ?? '';
  const nextLines = next ? next.replace(/\n$/u, '').split('\n') : [];
  const prevLines = prev ? prev.replace(/\n$/u, '').split('\n') : [];
  const preview = [...prevLines.slice(0, 5).map(line => '-' + line), ...nextLines.slice(0, 5).map(line => '+' + line)].slice(0, 5);
  const full = [...prevLines.map(line => '-' + line), ...nextLines.map(line => '+' + line)].join('\n');
  return {path, added: nextLines.length, removed: prevLines.length,
    addedChars: next.length, removedChars: prev.length, preview, full, available: true, note: ''};
}
function denyReasons() {
  return [
    pmText("不需要这个权限","This permission is not needed"),
    pmText("操作范围太大","The scope is too broad"),
    pmText("先别改这个文件","Do not change this file yet"),
    pmText("等我在电脑上看看","I will check on the computer first"),
    pmText("不是我要做的事","This is not what I asked for"),
  ];
}
function approvalQueue(view) {
  const items = [];
  for (const task of view?.tickets || []) for (const card of task.approvals || []) items.push({task, card});
  const at = item => new Date(item.card.expiresAt).getTime() || 0;
  items.sort((a, b) => at(a) - at(b)
    || String(a.task.taskId || '').localeCompare(String(b.task.taskId || ''))
    || String(a.card.requestId || '').localeCompare(String(b.card.requestId || '')));
  return items;
}
function approvalState(card, view, now = Date.now()) {
  if (!card) return 'gone';
  const owner = (view?.tickets || []).find(task => (task.approvals || []).some(item =>
    item.requestId === card.requestId && item.ticketId === card.ticketId && item.runId === card.runId &&
    item.instanceId && item.instanceId === card.instanceId));
  if (!owner) return 'gone';
  if ((owner.pendingApprovals || []).some(item => item.requestId === card.requestId)
      || (owner.uncertainApprovals || []).includes(card.requestId)) return 'pending';
  return Number(card.expiresAt) <= now ? 'expired' : 'active';
}
function activeApproval(view, now = Date.now()) {
  return approvalQueue(view).find(item => approvalState(item.card, view, now) === 'active') || null;
}
function byteLength(text) {
  const value = String(text ?? '');
  if (typeof TextEncoder === 'function') return new TextEncoder().encode(value).length;
  let size = 0;
  for (const ch of value) {
    const code = ch.codePointAt(0);
    size += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return size;
}
function reasonOk(text) {
  const value = String(text ?? '');
  if (!value.trim()) return false;
  if (byteLength(value) > 512) return false;
  if (/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(value)) return false;
  if (/(^|[^a-z0-9_-])(authorization:|bearer |api_key[=:]|access_token=|refresh_token=|token[=:]|password[=:]|secret[=:]|ghp_|github_pat_|ksh:)/i.test(value)) return false;
  for (const match of value.matchAll(/(^|[^a-z0-9_-])sk-/gi)) {
    const tail = value.slice(match.index + match[0].length).replace(/^\p{White_Space}+/u, '');
    if (/^["']/.test(tail) || byteLength(tail.split(/[\p{White_Space},;'"}\]]/u, 1)[0]) >= 12) return false;
  }
  return true;
}
function decideAction(task, card, decision, reason) {
  const action = {type: 'decide', taskId: task.taskId, requestId: card.requestId, instanceId: card.instanceId, decision, confirmed: true};
  if (decision === 'deny') action.reason = String(reason ?? '');
  return action;
}
function actionKey(action) { return JSON.stringify(action); }
function nextRequestId(prev, action, makeId) {
  const key = actionKey(action);
  return prev && prev.key === key ? prev.id : makeId();
}

// Local confirmation gate only. It is not server-side identity binding;
// real WebAuthn verification on the server is a leftover (needs new deps/migration).
const PASSKEY_STORE = 'kiana.pm.passkey.';
const GRACE_STORE = 'kiana.pm.grace.';
const GRACE_SETTING = 'kiana.pm.graceMinutes';
function pmStorage() { try { return typeof localStorage === 'undefined' ? null : localStorage; } catch { return null; } }
function loadPasskey(account) {
  try { return pmStorage()?.getItem(PASSKEY_STORE + account) || ''; } catch { return ''; }
}
function savePasskey(account, id) {
  try { if (id) pmStorage()?.setItem(PASSKEY_STORE + account, String(id)); } catch {}
}
function graceMinutes() {
  try {
    const value = Number(pmStorage()?.getItem(GRACE_SETTING) || 0);
    return [0, 5, 15, 60].includes(value) ? value : 0;
  } catch { return 0; }
}
function setGraceMinutes(minutes) {
  const value = [0, 5, 15, 60].includes(Number(minutes)) ? Number(minutes) : 0;
  try { pmStorage()?.setItem(GRACE_SETTING, String(value)); } catch {}
  return value;
}
function withinGrace(account) {
  if (!account) return false;
  try { return Number(pmStorage()?.getItem(GRACE_STORE + account) || 0) > Date.now(); } catch { return false; }
}
function markVerified(account) {
  try {
    const store = pmStorage();
    if (!store || !account) return;
    const minutes = graceMinutes();
    if (minutes > 0) store.setItem(GRACE_STORE + account, String(Date.now() + minutes * 60000));
    else store.removeItem(GRACE_STORE + account);
  } catch {}
}
function clearGrace(account) {
  try { if (account) pmStorage()?.removeItem(GRACE_STORE + account); } catch {}
}
function passkeyAvailable() {
  const api = typeof globalThis === 'undefined' ? undefined : globalThis.PublicKeyCredential;
  if (!api || typeof api.isUserVerifyingPlatformAuthenticatorAvailable !== 'function') return Promise.resolve(false);
  try { return Promise.resolve(api.isUserVerifyingPlatformAuthenticatorAvailable()).then(value => !!value, () => false); }
  catch { return Promise.resolve(false); }
}
function passkeyBytes(text) {
  if (typeof TextEncoder === 'function') return new TextEncoder().encode(text);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i) & 0xff;
  return bytes;
}
function base64url(bytes) {
  const table = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  let out = '';
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i], b = bytes[i + 1], c = bytes[i + 2];
    out += table[a >> 2] + table[((a & 3) << 4) | (b >> 4)];
    if (b !== undefined) out += table[((b & 15) << 2) | (c >> 6)];
    if (c !== undefined) out += table[c & 63];
  }
  return out;
}
function fromBase64url(text) {
  const table = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  const out = [];
  let buffer = 0, bits = 0;
  for (const ch of String(text).replace(/=+$/u, '')) {
    const value = table.indexOf(ch);
    if (value < 0) continue;
    buffer = (buffer << 6) | value;
    bits += 6;
    if (bits >= 8) { bits -= 8; out.push((buffer >> bits) & 0xff); }
  }
  return new Uint8Array(out);
}
function randomChallenge() {
  const bytes = new Uint8Array(32);
  const source = typeof crypto === 'undefined' ? null : crypto;
  if (source && typeof source.getRandomValues === 'function') source.getRandomValues(bytes);
  else for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  return base64url(bytes);
}
async function verifyApproval(account) {
  if (!(await passkeyAvailable())) return {ok: false, reason: 'unavailable'};
  try {
    const credentials = typeof navigator === 'undefined' ? null : navigator.credentials;
    if (!credentials) return {ok: false, reason: 'unavailable'};
    const challenge = fromBase64url(randomChallenge());
    const saved = loadPasskey(account);
    if (saved) {
      const options = {publicKey: {challenge, allowCredentials: [{type: 'public-key', id: fromBase64url(saved)}],
        userVerification: 'required', timeout: 60000}};
      if (typeof location !== 'undefined' && location.hostname) options.publicKey.rpId = location.hostname;
      const result = await credentials.get(options);
      if (!result) return {ok: false, reason: 'cancelled'};
      markVerified(account);
      return {ok: true};
    }
    const result = await credentials.create({publicKey: {
      challenge,
      rp: {name: 'Kiana'},
      user: {id: passkeyBytes(account), name: account, displayName: account},
      pubKeyCredParams: [{type: 'public-key', alg: -7}, {type: 'public-key', alg: -257}],
      authenticatorSelection: {authenticatorAttachment: 'platform', userVerification: 'required'},
      timeout: 60000
    }});
    if (!result) return {ok: false, reason: 'cancelled'};
    if (result.id) savePasskey(account, result.id);
    markVerified(account);
    return {ok: true};
  } catch (error) {
    if (error && error.name === 'NotAllowedError') return {ok: false, reason: 'cancelled'};
    return {ok: false, reason: 'unavailable'};
  }
}
function needsBiometric(task, card) {
  return !!card?.allowOnce && (!!task?.network || task?.access === 'write' || task?.access === 'execute');
}
function remainingText(expiresAt, now = Date.now()) {
  const left = Number(expiresAt) - now;
  if (!(left > 0)) return pmText("已过期","Expired");
  const seconds = Math.ceil(left / 1000);
  const minutes = Math.floor(seconds / 60), rest = seconds % 60;
  return pmText(`${minutes} 分 ${rest} 秒`, `${minutes}m ${rest}s`);
}
let approvalTicker = 0;
function tickCountdowns() {
  for (const el of document.querySelectorAll('[data-countdown]')) {
    const expires = Number(el.dataset.expires);
    el.textContent = remainingText(expires);
    if (expires <= Date.now()) {
      const card = el.closest('[data-approval]');
      if (card) for (const item of card.querySelectorAll('button')) item.disabled = true;
    }
  }
}
function startApprovalTicker() {
  if (approvalTicker || typeof setInterval !== 'function') return;
  approvalTicker = setInterval(tickCountdowns, 1000);
}

const live = t => ['queued','running'].includes(t.state);
const waiting = t => !!t.attention || t.approvals.length > 0 || (t.pendingApprovals || []).length > 0 || (t.uncertainApprovals || []).length > 0;
const rights = t => t.network ? pmText("写入、执行和联网","Writes, commands and network") :
  ({read:pmText("只读","Read-only"),write:pmText("写入","Write"),execute:pmText("写入和执行","Write and run commands")})[t.access];
const attention = {
  choose_time:'请明确时间的含义；在确认之前不会派工。',
  confirm_dispatch:'请核对目标、权限与验收条件，选择设备后确认派工。',
  needs_criteria:'写入或执行类工单需要明确的验收标准。请补充验收条件后确认派工。',
  choose_project:'请选择项目与设备。', choose_device:'请选择接单设备。',
  device_unavailable:'指定设备不可用，请选择其他设备。',
  no_eligible_device:'没有满足要求的在线设备。请检查执行者和权限。',
  needs_review:'请在执行设备上复核验收结果。', expired:'派工已超时，请核对现场进度。',
  rejected:'设备未接单或未返回有效回执。'
};
const tabs={chat:pmText("对话","Conversation"),active:pmText("进行中","Active"),needs:pmText("需要你","Needs attention"),history:pmText("记录","History")};
const blank={
  active:[pmText("没有进行中的工单","No active tickets"),pmText("告诉管家想完成什么，项目和进度会显示在这里。","Ask the assistant to start work. Projects and progress appear here.")],
  needs:[pmText("暂时不需要你处理","Nothing needs attention"),pmText("设备选择、操作审批和需要复核的结果会显示在这里。","Device selection, approvals and work awaiting review appear here.")],
  history:[pmText("还没有交付记录","No delivery history"),pmText("任务结束后，可以在这里查看结果和验收条件。","Results and acceptance criteria appear here after a task finishes.")]
};
const fact=(text,code=false)=>node('div',text,code?'fact code':'fact');
const criteriaDrafts=new Map();
const timeDrafts=new Map();
function clearCriteriaDrafts(){criteriaDrafts.clear();timeDrafts.clear();}
function button(text,action,primary=false) {
  const el=node('button',text,primary?'action positive':'action');
  el.type='button'; el.onclick=action; return el;
}
function timeVerifiable(time) {
  if(!time)return true;
  if(typeof time.timezone!=='string'||!time.timezone)return false;
  const values=[time.earliestStart,time.deadline].filter(value=>value!=null);
  if(!values.length||values.some(value=>typeof value!=='number'||!Number.isFinite(value)))return false;
  try {
    const format=new Intl.DateTimeFormat(document.documentElement.lang,{timeZone:time.timezone,year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false,timeZoneName:'longOffset'});
    for(const value of values)format.format(new Date(value));
    return true;
  }catch{return false;}
}
function timeFacts(time) {
  if(!time)return [];
  if(!timeVerifiable(time))return [fact(pmText('时间或时区无法在此浏览器核对，请重新设置时间后再派工。','The time or time zone cannot be verified in this browser. Set the time again before dispatch.'))];
  const lines=[];
  for(const [key,zh,en] of [['earliestStart','最早能动手','Earliest start'],['deadline','最迟要交给我','Delivery deadline']]){
    if(time[key]==null)continue;
    const date=new Date(time[key]);
    const formatted=new Intl.DateTimeFormat(document.documentElement.lang,{timeZone:time.timezone,year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false,timeZoneName:'longOffset'}).format(date);
    lines.push(fact(pmText(zh,en)+'：'+formatted+' · '+(time.timezone||pmText('时区未知','Unknown time zone'))));
  }
  if(lines.length)lines.push(fact(pmText('夏令时回拨时本地时间可能出现两次；这里采用浏览器默认选择的时刻，请核对上方 UTC 偏移。如需另一次，目前请改用不重复的时间。','A local time can occur twice when daylight saving time ends. The browser selects one occurrence by default; check the UTC offset above. The other occurrence cannot currently be selected; choose a time outside the repeated hour.')));
  if(lines.length)lines.push(fact(pmText('预算尚未核实，暂时估不准耗时，不能保证按时交付。定时自动派发暂不可用；到最早开始时间后，请回来选择设备并确认。','Budget is unverified and duration is unknown; delivery by the deadline is not guaranteed. Automatic scheduled dispatch is unavailable; return after the earliest start to choose a device and confirm.')));
  return lines;
}
function focusIdentity(el,taskId,action,requestId='',instanceId='') {
  el.dataset.focusTask=String(taskId??'');
  const key=[String(taskId??''),String(requestId??''),String(action)];
  if(instanceId)key.push(String(instanceId));
  el.dataset.focusKey=JSON.stringify(key);
  return el;
}
function contract(task) {
  const device=view.devices.find(d=>d.id===task.device);
  const content=[fact(task.objective),fact((task.project||pmText("待选项目","Select a project"))+' · '+
    (device?.name||task.device||pmText("待选设备","Select a device"))+' · '+rights(task))];
  content.push(...timeFacts(task.time));
  if(task.device) content.push(fact(pmText("设备编号 ","Device ID ")+task.device,true));
  if(task.plan){
    content.push(fact(task.plan.reason),fact(task.plan.routingNote));
    if(task.plan.suggestedDevice)content.push(fact(pmText("建议设备 ","Suggested device ")+task.plan.suggestedDevice,true));
  }
  const list=node('ul');
  for (const [i, check] of task.acceptanceCriteria.entries()) {
    const auto = task.criteriaAuto?.[i];
    const tag = auto === undefined ? '' : auto ? '（自动验收）' : '（需人工核对）';
    list.append(node('li',check+tag));
  }
  content.push(node('strong',pmText("验收条件","Acceptance criteria")),list);
  return content;
}
function approvalDeviceName(task) {
  const device = view.devices.find(d => d.id === task.device);
  return device?.name || task.device || pmText("待选设备","Select a device");
}
function impactLines(impact) {
  const lines = [];
  for (const file of impact.files) lines.push(file);
  for (const url of impact.urls) lines.push(url);
  if (impact.command) lines.push(pmText("命令 ","Command ")+impact.command);
  return lines;
}
function approvalBrief(task, card) {
  const impact = approvalImpact(card, task);
  const risk = approvalRisk(card, task);
  const lines = [];
  lines.push(node('strong', pmText("要做什么","What it does")));
  lines.push(fact(impact.whatItDoes));
  lines.push(node('p', (task.project || pmText("待选项目","Select a project")) + ' · ' +
    approvalDeviceName(task) + ' · ' + rights(task), 'muted'));
  lines.push(node('strong', pmText("为什么","Why")));
  lines.push(fact(impact.why));
  lines.push(node('strong', pmText("影响","Impact")));
  const all = impactLines(impact);
  if (!all.length) lines.push(fact(pmText("只确认权限，没有文件或网址","Permission only; no files or URLs")));
  for (const line of all.slice(0, 2)) lines.push(fact(line, true));
  if (all.length > 2) {
    const more = node('details', undefined, 'impact-more');
    more.append(node('summary', pmText("还有 ", "More ") + (all.length - 2) + pmText(" 项"," items")));
    for (const line of all.slice(2)) more.append(fact(line, true));
    lines.push(more);
  }
  lines.push(node('strong', pmText("风险程度","Risk")));
  const label = {high: pmText("高风险","High risk"), medium: pmText("中等风险","Medium risk"), low: pmText("低风险","Low risk")}[risk.level];
  lines.push(node('p', label + ' · ' + risk.text, 'risk risk-' + risk.level));
  const time = node('p', undefined, 'muted');
  const countdown = node('span', remainingText(card.expiresAt), 'countdown');
  countdown.dataset.countdown = '';
  countdown.dataset.expires = String(card.expiresAt);
  time.append(pmText("剩余时间 ","Time left "), countdown);
  lines.push(time);
  return lines;
}
function approvalTech(task, card) {
  const expires = new Date(card.expiresAt).toLocaleString(document.documentElement.lang, {hour12:false});
  const detail = node('details', undefined, 'tech');
  detail.append(node('summary', pmText("技术细节","Technical details")));
  detail.append(fact(pmText("请求编号 ","Request ID ")+card.requestId, true));
  detail.append(fact(pmText("工单编号 ","Ticket ID ")+(card.ticketId||task.taskId), true));
  if (task.device) detail.append(fact(pmText("设备编号 ","Device ID ")+task.device, true));
  if (card.workId !== undefined) detail.append(fact(pmText("工作编号 ","Work ID ")+card.workId, true));
  if (card.runId) detail.append(fact(pmText("运行编号 ","Run ID ")+card.runId, true));
  detail.append(fact(pmText("工具 ","Tool ")+card.tool, true));
  detail.append(fact(pmText("原始摘要 ","Raw summary ")+String(card.summary ?? ''), true));
  detail.append(fact(pmText("有效期至 ","Expires ")+expires, true));
  detail.append(fact(pmText("决定提交后等待执行设备回报。","After a decision is submitted, wait for the executor to report.")));
  return detail;
}
function diffView(card) {
  const diff = diffSummary(card);
  const wrap = node('div', undefined, 'diff-summary');
  if (!diff.available) { wrap.append(fact(diff.note)); return wrap; }
  wrap.append(node('strong', pmText("差异摘要","Diff summary")));
  wrap.append(fact((diff.path ? diff.path + ' · ' : '') +
    pmText("新增 ", "added ") + diff.added + pmText(" 行", " lines") +
    pmText("，删除 ", ", removed ") + diff.removed + pmText(" 行", " lines"), true));
  if (diff.preview.length) wrap.append(fact(diff.preview.join('\n'), true));
  if (diff.full) {
    const full = node('details', undefined, 'diff-full');
    full.append(node('summary', pmText("展开完整内容","Show full content")));
    full.append(fact(diff.full, true));
    wrap.append(full);
  }
  return wrap;
}
function approvalDetails(task, card, decision) {
  const impact = approvalImpact(card, task);
  const expires = new Date(card.expiresAt).toLocaleString(document.documentElement.lang, {hour12:false});
  const rows = [...approvalBrief(task, card)];
  rows.push(node('strong', pmText("完整内容","Full details")));
  rows.push(fact(pmText("请求使用 ","Request to use ")+card.tool));
  if (card.reason) rows.push(fact(card.reason));
  if (card.summary) rows.push(fact(card.summary, true));
  for (const file of impact.files) rows.push(fact(file, true));
  for (const url of impact.urls) rows.push(fact(url, true));
  if (impact.command) rows.push(fact(pmText("完整命令 ","Full command ")+impact.command, true));
  rows.push(diffView(card));
  rows.push(fact(pmText("有效期至 ","Expires ")+expires));
  rows.push(fact(decision === 'ticket' ? pmText("该工单中匹配本次规则的操作将获得许可。","Matching actions will be allowed for this ticket.") :
    decision === 'deny' ? pmText("本次请求将被拒绝。","This request will be denied.") :
    pmText("仅本次操作有效。","Allows only this action.")));
  rows.push(approvalTech(task, card));
  return rows;
}
function approval(task,card) {
  const box=node('div',undefined,'ask-box approval-card');
  box.dataset.approval=card.requestId;
  box.dataset.task=task.taskId;
  box.tabIndex=-1;
  box.setAttribute('aria-label',pmText('审批请求 ','Approval request ')+card.requestId);
  box.dataset.expires=String(card.expiresAt);
  box.append(...approvalBrief(task,card));
  const actions=node('div',undefined,'actions approval-actions');
  const deny=node('button',pmText("拒绝并说明","Deny with a reason"),'action negative');
  deny.type='button';
  focusIdentity(deny,task.taskId,'decision:deny',card.requestId,card.instanceId);
  deny.onclick=()=>review(task,decideAction(task,card,'deny',''),pmText("拒绝并说明","Deny with a reason"),
    approvalDetails(task,card,'deny'),{deny:true,approvalCard:card});
  actions.append(deny);
  if(card.allowTicket){
    const ticketButton=node('button',pmText("本次派工允许","Allow for this ticket"),'action');
    ticketButton.type='button';
    focusIdentity(ticketButton,task.taskId,'decision:ticket',card.requestId,card.instanceId);
    ticketButton.onclick=()=>review(task,decideAction(task,card,'ticket'),pmText("本次派工允许","Allow for this ticket"),
      approvalDetails(task,card,'ticket'),{approve:true,approvalCard:card,highRisk:highRisk(card,task)});
    actions.append(ticketButton);
  }
  if(card.allowOnce){
    const allow=node('button',pmText("允许一次","Allow once"),'action positive');
    allow.type='button';
    focusIdentity(allow,task.taskId,'decision:once',card.requestId,card.instanceId);
    allow.onclick=()=>review(task,decideAction(task,card,'once'),pmText("允许一次","Allow once"),
      approvalDetails(task,card,'once'),{approve:true,approvalCard:card,highRisk:highRisk(card,task)});
    actions.append(allow);
  }
  box.append(actions);
  if(card.instanceId && typeof reminderControls==='function') box.append(reminderControls(task,card));
  if(!card.allowOnce&&!card.allowTicket) box.append(fact(pmText("信息不完整，请在执行设备上核对。","Incomplete details — check on the executor device.")));
  box.append(approvalTech(task,card));
  if(Number(card.expiresAt)<=Date.now()) for(const item of box.querySelectorAll('button')) item.disabled=true;
  return box;
}
function approvalQueueBlock() {
  const queue=approvalQueue(view).filter(item=>approvalState(item.card,view)==='active');
  if(!queue.length) return null;
  const current=queue.find(item=>typeof reminderTarget!=='undefined' && reminderTarget && item.task.taskId===reminderTarget.taskId && item.card.requestId===reminderTarget.requestId && item.card.instanceId===reminderTarget.instanceId)||queue[0];
  const block=node('section',undefined,'approval-queue');
  block.id='approval-queue';
  const index=queue.indexOf(current);
  block.append(node('strong',pmText("待审批 ","Waiting for approval ")+(index+1)+'/'+queue.length,'queue-head'));
  if(queue.length>1){
    const move=offset=>{const selected=queue[(index+offset+queue.length)%queue.length];
      reminderTarget={taskId:selected.task.taskId,requestId:selected.card.requestId,instanceId:selected.card.instanceId};renderCards();};
    const previous=button(pmText('上一条审批','Previous approval'),()=>move(-1));
    const next=button(pmText('下一条审批','Next approval'),()=>move(1));
    if(typeof focusIdentity==='function'){
      focusIdentity(previous,current.task.taskId,'reminder:previous',current.card.requestId,current.card.instanceId);
      focusIdentity(next,current.task.taskId,'reminder:next',current.card.requestId,current.card.instanceId);
    }
    block.append(previous,next);
  }
  block.append(node('p',pmText("处理完自动到下一个。","The next one follows automatically."),'muted'));
  block.append(approval(current.task,current.card));
  return block;
}
function canEditTime(task,now=Date.now()){
  return task.state==='queued'&&!task.device&&(!task.expiresAt||task.expiresAt>now)
    &&(task.time?.deadline==null||task.time.deadline>now);
}
function timeChoice(task){
  const box=node('section',undefined,'time-choice');
  box.append(node('strong',pmText('明确时间要求','Clarify time requirements')));
  const select=document.createElement('select');
  select.setAttribute('aria-label',pmText('时间要求的含义','Meaning of the time requirement'));
  for(const [value,zh,en] of [['','请选择','Choose'],['none','没有时间要求','No time requirement'],['start','最早能动手','Earliest start'],['deadline','最迟要交给我','Delivery deadline'],['both','同时指定开始和截止','Both start and deadline']]){
    const option=node('option',pmText(zh,en));option.value=value;select.append(option);
  }
  const start=document.createElement('input'),end=document.createElement('input');
  start.type=end.type='datetime-local';start.step=end.step='60';
  start.setAttribute('aria-label',pmText('最早能动手','Earliest start'));
  end.setAttribute('aria-label',pmText('最迟要交给我','Delivery deadline'));
  focusIdentity(select,task.taskId,'time:meaning');
  focusIdentity(start,task.taskId,'time:start');
  focusIdentity(end,task.taskId,'time:deadline');
  const currentZone=Intl.DateTimeFormat().resolvedOptions().timeZone||'';
  const draft=timeDrafts.get(task.taskId);
  const zoneChanged=!!draft&&draft.zone!==currentZone;
  if(zoneChanged)timeDrafts.delete(task.taskId);
  const saved=zoneChanged?null:draft;
  const zone=saved?.zone||currentZone;
  if(saved){select.value=saved.meaning;start.value=saved.start;end.value=saved.deadline;}
  const startLabel=node('label',pmText('最早能动手','Earliest start'));startLabel.append(start);
  const endLabel=node('label',pmText('最迟要交给我','Delivery deadline'));endLabel.append(end);
  const sync=()=>{startLabel.hidden=!['start','both'].includes(select.value);endLabel.hidden=!['deadline','both'].includes(select.value);};
  const saveDraft=()=>timeDrafts.set(task.taskId,{meaning:select.value,start:start.value,deadline:end.value,zone});
  select.onchange=()=>{sync();saveDraft();};start.oninput=end.oninput=saveDraft;sync();
  box.append(select,startLabel,endLabel,fact(pmText('时间按本机时区填写：','Times use your device time zone: ')+(zone||pmText('无法确定','unknown'))));
  if(zoneChanged)box.append(fact(pmText('本机时区已改变，旧时间输入已清空，请重新填写。','Your device time zone changed. The old time input was cleared; enter it again.')));
  box.append(focusIdentity(button(pmText('核对时间要求','Review time requirements'),()=>{
    if(!select.value)return warn(pmText('请先选择时间要求的含义。','Choose what the time requirement means first.'));
    if((['start','both'].includes(select.value)&&!start.value)||(['deadline','both'].includes(select.value)&&!end.value))return warn(pmText('请填写所选的日期和时间。','Enter the selected date and time.'));
    let time=null;
    try{
      if(select.value!=='none'){
        if(zone!==Intl.DateTimeFormat().resolvedOptions().timeZone)throw new Error(pmText('本机时区已改变，请重新打开工单并选择时间。','Your time zone changed. Reopen the ticket and choose the time.'));
        time=parseTimeValues(['start','both'].includes(select.value)?start.value:'',['deadline','both'].includes(select.value)?end.value:'',zone);
      }
    }catch(error){return warn(error.message);}
    const label=pmText('确认时间要求','Confirm time requirements');
    const details=[fact(label),...(time?timeFacts(time):[fact(pmText('没有时间要求','No time requirement'))]),fact(pmText('确认时间不会直接派工；之后仍需核对设备和权限。','Confirming the time does not dispatch; the device and permissions still need review.'))];
    review(task,{type:'set_time',taskId:task.taskId,time,confirmed:true},label,details);
  },true),task.taskId,'time:review'));
  return box;
}
function ticket(task,opened) {
  const item=node('details'), summary=node('summary'), top=node('div',undefined,'item-head');
  item.dataset.task=task.taskId;
  item.open=opened;
  const availableCount=task.approvals.filter(card=>approvalState(card,view)==='active').length;
  const pendingCount=new Set([...(task.pendingApprovals||[]).map(p=>p.requestId),...(task.uncertainApprovals||[])]).size;
  const label=availableCount?pmText("待审批","Waiting for approval"):
    pendingCount?pmText("审批状态未知","Approval status unknown"):
    task.state==='queued'&&task.attention==='device_unavailable'?pmText("需要换设备","Choose another device"):states[task.state];
  focusIdentity(summary,task.taskId,'ticket-title');
  top.append(node('span',task.project||pmText("待选项目","Select a project"),'alias'),node('span',
    label, 'state '+(availableCount||pendingCount?'queued':task.state)));
  const time=new Date(task.updatedAt).toLocaleString(document.documentElement.lang,{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});
  summary.append(top,node('p',task.objective,'objective'),node('span',time+' · '+rights(task),'stamp'));
  const detail=node('div',undefined,'detail');
  if(task.state==='needs_review'&&task.reasonCode==='approval_expired')
    detail.append(fact(pmText('审批过期，未及时处理','Approval expired before anyone responded.')));
  if(task.attention&&(!task.plan||attention[task.attention]))detail.append(node('p',attention[task.attention]||'请核对设备和权限。'));
  const canSetTime=canEditTime(task);
  if(canSetTime&&(task.attention==='choose_time'||task.time))detail.append(timeChoice(task));
  if(task.time?.deadline!=null&&task.time.deadline<=Date.now())detail.append(fact(pmText('交付截止时间已过，请新建工单。','The deadline has passed. Create a new ticket.')));
  const unverifiedTime=!timeVerifiable(task.time);
  const futureStart=task.time?.earliestStart!=null&&task.time.earliestStart>Date.now();
  const expiredDeadline=task.time?.deadline!=null&&task.time.deadline<=Date.now();
  if(futureStart)detail.append(fact(pmText('定时自动派发暂不可用。请在最早开始时间后回来选择设备并确认。','Automatic scheduled dispatch is unavailable. Return after the earliest start to choose a device and confirm.')));
  if(task.attention==='needs_criteria'&&!futureStart&&!expiredDeadline&&!unverifiedTime){
    const area=document.createElement('textarea');
    area.rows=3; area.className='criteria-input';
    area.placeholder='每行一条验收条件，例如 file:README.md exists';
    area.setAttribute('aria-label','验收条件');
    focusIdentity(area,task.taskId,'criteria-input');
    area.value=criteriaDrafts.get(task.taskId)??'';
    area.oninput=()=>{
      if(area.value)criteriaDrafts.set(task.taskId,area.value);
      else criteriaDrafts.delete(task.taskId);
    };
    detail.append(area);
    for(const option of task.choices||[]){
      const label=pmText("补条件后派给 ","Add criteria and dispatch to ")+option.name+' · '+option.project;
      detail.append(focusIdentity(button(label,()=>{
        const acceptanceCriteria=area.value.split('\n').map(v=>v.trim()).filter(Boolean);
        if(!acceptanceCriteria.length)return warn(pmText("请先填写至少一条验收条件。","Add at least one acceptance criterion first."));
        review(task,{type:'choose',taskId:task.taskId,device:option.device,project:option.project,acceptanceCriteria,confirmed:true},
          label,[fact(label),...contract({...task,...option,acceptanceCriteria,criteriaAuto:undefined}),
            fact(pmText("确认后才会发送到执行设备。","Sent to the executor only after confirmation."))]);
      }),task.taskId,`choose:${option.device}:${option.project}`));
    }
  }else if(task.attention!=='choose_time'&&!futureStart&&!expiredDeadline&&!unverifiedTime)for(const option of task.choices||[]){
    const title=pmText("派给 ","Dispatch to ")+option.name+' · '+option.project;
    detail.append(focusIdentity(button(title,()=>review(task,
      {type:'choose',taskId:task.taskId,device:option.device,project:option.project,confirmed:true},
      pmText("派工","Dispatch"),[fact(title),...contract({...task,...option})]),true),task.taskId,`choose:${option.device}:${option.project}`));
  }
  if(pendingCount)detail.append(fact(pmText(pendingCount+" 项审批状态未知，请在执行设备核对。",pendingCount+" approval(s) unknown; check the executor.")));
  if(task.approvals.some(card=>!card.instanceId))detail.append(fact(pmText("执行设备尚未提供审批身份，请在执行设备处理。","The executor has not provided an approval identity. Handle it on the executor.")));
  if(availableCount)detail.append(fact(pmText(availableCount+" 项待审批，见上方。",availableCount+" approval(s) waiting above.")));
  detail.append(...contract(task).slice(1));
  if(task.state==='cancelled'){
    const late=task.lateResult;
    if(late){
      const info={
        completed:'取消后收到完成回执，文件可能已生成，请核对项目。',
        failed:'取消后收到失败回执，请核对已执行的操作。',
        cancelled:'执行端已确认取消。'
      };
      detail.append(fact(info[late.status]||'收到执行端补报，请核对项目。'));
      if(late.summary) detail.append(fact(late.summary));
      if(late.ticketId) detail.append(fact('执行端工单 '+late.ticketId,true));
    } else if(task.cancellationRequestedAt!=null){
      detail.append(fact('派工已取消，执行端尚未确认。'));
    }
  }
  const receipt=task.receipt;
  if(receipt) detail.append(fact('检查结果 · '+(checks[receipt.checks]||'待核对')),
    fact('工具调用 '+(receipt.toolCalls??'—')+' 次 · 证据 '+(receipt.evidence??'—')+' 项'));
  detail.append(node('p',pmText("工单 ","Ticket ")+task.taskId,'muted'));
  if(live(task)) detail.append(focusIdentity(button(pmText("取消派工","Cancel dispatch"),()=>review(task,{type:'cancel',taskId:task.taskId},
    pmText("取消派工","Cancel dispatch"),[...contract(task),fact('已经执行的改动仍需在项目中核对。')])),task.taskId,'cancel'));
  detail.append(focusIdentity(pmTicketLink(task.taskId),task.taskId,'ticket-link'));
  item.append(summary,detail);return item;
}
function renderCards(){
  const list=$('#briefs'), opened=new Map([...list.querySelectorAll('details[data-task]')].map(el=>[el.dataset.task,el.open]));
  const pending=new Set(view.tickets.filter(t=>t.attention==='needs_criteria').map(t=>t.taskId));
  for(const id of criteriaDrafts.keys())if(!pending.has(id))criteriaDrafts.delete(id);
  const editableTimes=new Set(view.tickets.filter(t=>canEditTime(t)&&(t.attention==='choose_time'||t.time)).map(t=>t.taskId));
  for(const id of timeDrafts.keys())if(!editableTimes.has(id))timeDrafts.delete(id);
  const rows=view.tickets.filter(t=>tab==='needs'?waiting(t):tab==='active'?live(t):!live(t));
  const count=view.tickets.filter(waiting).length;
  for(const button of document.querySelectorAll('[data-tab]')) {
    const selected=button.closest('nav')?(mobileTab===button.dataset.tab):(tab===button.dataset.tab);
    button.setAttribute('aria-pressed',selected);
    if(button.querySelector('b'))button.querySelector('b').textContent=count||'';
  }
  $('#count').textContent=rows.length;
  $('.rail-head h2').textContent=mobile.matches?tabs[tab]:pmText("工作清单","Work list");
  $('main').classList.toggle('show-projects',mobileTab!=='chat');
  const offset=list.scrollTop;
  const focused=list.contains(document.activeElement) ? document.activeElement : null;
  const focusKey=focused?.dataset.focusKey;
  const focusTask=focused?.dataset.focusTask || focused?.closest('[data-task]')?.dataset.task || '';
  const selection=focused&&typeof focused.selectionStart==='number'
    ? [focused.selectionStart,focused.selectionEnd] : null;
  const queueBlock=approvalQueueBlock();
  const focusOwner=focusTask && view.tickets.find(task=>task.taskId===focusTask);
  const focusTitleVisible=focusOwner && rows.some(task=>task.taskId===focusTask);
  let hiddenTitle=null;
  if(focusOwner&&!focusTitleVisible){
    hiddenTitle=node('p',pmText("工单：","Ticket: ")+(focusOwner.objective||focusOwner.taskId),'focus-fallback');
    hiddenTitle.tabIndex=-1;
    hiddenTitle.setAttribute('aria-label',pmText("工单标题：","Ticket title: ")+
      (focusOwner.objective||focusOwner.taskId)+' · '+focusOwner.taskId);
    focusIdentity(hiddenTitle,focusTask,'ticket-title');
  }
  list.replaceChildren(...(queueBlock?[queueBlock]:[]),...(hiddenTitle?[hiddenTitle]:[]),
    ...rows.map(t=>ticket(t,opened.get(t.taskId)??waiting(t))));
  if(!rows.length&&!queueBlock){
    const empty=node('div',undefined,'empty');
    empty.append(node('strong',blank[tab][0]),node('span',blank[tab][1]));
    list.append(empty);
  }
  const exact=focusKey && [...list.querySelectorAll('[data-focus-key]')]
    .find(el=>el.dataset.focusKey===focusKey);
  const titleKey=focusTask && JSON.stringify([focusTask,'','ticket-title']);
  const fallback=titleKey && [...list.querySelectorAll('[data-focus-key]')]
    .find(el=>el.dataset.focusKey===titleKey);
  const target=exact || fallback;
  if(target){
    target.focus({preventScroll:true});
    if(target===exact&&selection&&typeof target.setSelectionRange==='function')
      try{target.setSelectionRange(selection[0],selection[1]);}catch{}
  }
  startApprovalTicker();
  list.scrollTop=offset;
}
// A reading position belongs to the current signed-in page session only.
let chatBookmark=null, chatDeferred=false, chatRendered=null, chatPending=null, chatUnread=false;
function chatAtEnd(){
  const scroll=$('#scroll');
  return scroll.scrollHeight-scroll.scrollTop-scroll.clientHeight<80;
}
function chatCapture(){
  const scroll=$('#scroll'), thread=$('#messages');
  const saved={atEnd:chatAtEnd(),top:scroll.scrollTop};
  if(saved.atEnd)return saved;
  const bounds=scroll.getBoundingClientRect();
  const x=Math.max(bounds.left+1,Math.min(bounds.right-1,bounds.left+bounds.width/2));
  const y=bounds.top+1;
  const point=document.caretPositionFromPoint?.(x,y);
  const range=point?null:document.caretRangeFromPoint?.(x,y);
  const target=point?.offsetNode??range?.startContainer;
  const offset=point?.offset??range?.startOffset;
  const element=target?.nodeType===1?target:target?.parentElement;
  const message=element?.closest('[data-chat-key]');
  if(!message||!thread.contains(message)||target.nodeType!==3)return saved;
  const walker=document.createTreeWalker(message,NodeFilter.SHOW_TEXT);
  let count=0,current;
  while((current=walker.nextNode())){
    if(current===target){
      const marker=document.createRange();marker.setStart(current,offset);marker.collapse(true);
      saved.key=message.dataset.chatKey;saved.offset=count+offset;
      saved.y=marker.getBoundingClientRect().top-bounds.top;
      break;
    }
    count+=current.length;
  }
  return saved;
}
function chatRestore(saved){
  if(!saved)return;
  const scroll=$('#scroll');
  if(saved.atEnd){scroll.scrollTop=scroll.scrollHeight;return;}
  const message=[...$('#messages').querySelectorAll('[data-chat-key]')].find(el=>el.dataset.chatKey===saved.key);
  if(message){
    const walker=document.createTreeWalker(message,NodeFilter.SHOW_TEXT);
    let remaining=saved.offset,current;
    while((current=walker.nextNode())){
      if(remaining<=current.length){
        const marker=document.createRange();marker.setStart(current,remaining);marker.collapse(true);
        const delta=marker.getBoundingClientRect().top-scroll.getBoundingClientRect().top-saved.y;
        if(delta)scroll.scrollTop+=delta;
        return;
      }
      remaining-=current.length;
    }
  }
  if(scroll.scrollTop!==saved.top)scroll.scrollTop=saved.top;
}
function chatNotice(){
  const button=$('#pm-new-messages');
  button.hidden=!chatUnread;
  button.textContent=pmText('有新消息，查看最新','New messages, view latest');
}
function chatReset(){chatBookmark=null;chatDeferred=false;chatRendered=null;chatPending=null;chatUnread=false;chatNotice();}
function chatLatest(){
  chatUnread=false;chatBookmark={atEnd:true};chatNotice();
  const scroll=$('#scroll');scroll.scrollTop=scroll.scrollHeight;
}
function chatHide(){chatBookmark=chatCapture();}
function chatShow(){
  if(chatDeferred){chatDeferred=false;renderChat();}
  else chatRestore(chatBookmark);
  chatBookmark=null;
}
function renderChat() {
  const scroll=$('#scroll'), thread=$('#messages');
  const next=JSON.stringify(view.conversation);
  const previous=chatRendered===null?null:JSON.parse(chatRendered);
  const appended=previous&&view.conversation.length>0&&(
    JSON.stringify(previous.at(-1))!==JSON.stringify(view.conversation.at(-1))||
    (view.conversation.length>previous.length&&previous.every((message,index)=>
      JSON.stringify(message)===JSON.stringify(view.conversation[index]))));
  if(appended&&!(chatBookmark?.atEnd??chatAtEnd()))chatUnread=true;
  if(mobile.matches&&mobileTab!=='chat'){
    chatDeferred=true;chatNotice();return;
  }
  const pendingText=planning?JSON.stringify([planning.id,planning.text,planning.isRetry]):null;
  if(next===chatRendered&&pendingText===chatPending)return;
  const saved=chatBookmark||chatCapture();
  const atEnd=saved.atEnd;
  const fragment=document.createDocumentFragment();
  let lastRole;
  for(const [index,m] of view.conversation.entries()){
    if(m.role==='user'){
      const row=node('article');row.append(node('div',m.text,'user'));fragment.append(row);
    }else if(lastRole==='pm'){
      const answer=node('div',undefined,'answer');answer.append(pmMarkdown(m.text));fragment.lastElementChild.append(answer);
    }else{
      const row=pair(null,'');
      (row.querySelector('.answer')??row).append(pmMarkdown(m.text));fragment.append(row);
    }
    const item=fragment.lastElementChild;
    const content=m.role==='user'?item.querySelector('.user'):[...item.querySelectorAll('.answer')].at(-1);
    if(content)content.dataset.chatKey=JSON.stringify([m.role,m.at,m.text,view.conversation.slice(0,index).filter(previous=>previous.role===m.role&&previous.at===m.at&&previous.text===m.text).length]);
    lastRole=m.role;
  }
  if(planning){
    const row=node('article');row.dataset.pending='true';
    if(planning.isRetry)row.append(node('div',pmText('正在核对上次提交…','Checking the previous submission…')));
    else {
      row.append(node('div',planning.text,'user'));
      row.append(node('small',pmText('本次正在提交…','Submitting this message…')));
    }
    fragment.append(row);
  }
  $('#welcome').hidden=view.conversation.length>0||!!planning;
  thread.replaceChildren(fragment);
  chatRendered=next;chatPending=pendingText;
  if(atEnd){scroll.scrollTop=scroll.scrollHeight;chatUnread=false;}
  else chatRestore(saved);
  chatNotice();
}
