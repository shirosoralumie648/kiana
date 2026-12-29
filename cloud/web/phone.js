// 手机浏览器端：领取一次性配对，解密展示电脑上的对话，并把指令加密发回电脑。
// 线格式（解密后的 JSON）：
//   snapshot      { type, title, state, model, permission, messages, todos, tools, approvals }
//   snapshot-part { type, id, index, total, data }   data 是快照 JSON 的字符串分片
//   delta / approval / status   同名字段的部分更新
// messages: [{ role, text }]；todos: [{ text, done }]；tools: [{ title, state }]；approvals: [{ id, tool, detail }]
import { DESKTOP_TO_PHONE, PHONE_TO_DESKTOP, generateKeyPair, b64urlEncode, b64urlDecode, seal, open } from "/phone-e2ee.mjs?v=2";

const PAIR_VERSION = 2;
const UPDATE_PROMPT = "请更新电脑上的 Kiana，刷新手机网页，再扫描电脑上 /phone 生成的二维码。";
const byId = (id) => document.getElementById(id);
const decoder = new TextDecoder();
const encoder = new TextEncoder();
const ROLE = new Map([["user", "你"], ["assistant", "Agent"], ["tool", "工具"], ["system", "系统"]]);
const FIELDS = ["title", "state", "model", "permission", "messages", "todos", "tools", "approvals"];

const app = {
  pairingKey: null,
  pairId: "",
  desktopPub: null,
  keys: null,
  lastSeq: 0,
  buffer: new Map(),
  awaiting: false,
  awaitingId: "",
  awaitingParts: null,
  resyncTimer: 0,
  cmdSeq: 0,
  outbox: [],
  approvalState: new Map(),
  clientToApproval: new Map(),
  approvalEntries: new Map(),
  partId: "",
  doc: { title: "", state: "", model: "", permission: "", messages: [], todos: [], tools: [], approvals: [] },
  outgoing: [],
  parts: new Map(),
  ws: null,
  retry: 0,
  stopped: false,
  timer: 0,
  pinger: 0,
};

function readPairing() {
  const fragment = location.hash;
  if (!fragment) return null;
  try {
    history.replaceState(null, "", location.pathname + location.search);
    const match = /^#pair=([A-Za-z0-9_-]{43})\.([A-Za-z0-9_-]{43})$/.exec(fragment);
    if (!match) return { outdated: true };
    b64urlDecode(match[1]);
    return { token: match[1], key: b64urlDecode(match[2]) };
  } catch {
    return null;
  }
}

function signinHref() {
  return "/api/auth/github?return=" + encodeURIComponent("/phone");
}

function gate(text, signin) {
  byId("gate").hidden = false;
  byId("app").hidden = true;
  byId("gate-text").textContent = text;
  const link = byId("signin");
  link.hidden = !signin;
  if (signin) link.href = signin;
}

function banner(text) {
  const el = byId("banner");
  el.textContent = text || "";
  el.hidden = !text;
}

function connection(text) {
  byId("connection").textContent = text;
}

function newClientId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let out = "";
  for (const byte of bytes) out += byte.toString(16).padStart(2, "0");
  return out;
}

async function boot() {
  const pairing = readPairing();
  let keys;
  try {
    let loggedIn;
    try {
      loggedIn = (await fetch("/api/auth/status")).ok;
    } catch {
      gate("无法连接账号服务，请检查网络后重新扫码。", null);
      return;
    }
    if (app.stopped) return;
    if (loggedIn && pairing?.outdated) {
      gate(UPDATE_PROMPT, null);
      return;
    }
    if (!pairing || !loggedIn) {
      gate(
        loggedIn
          ? "请在电脑上输入 /phone，扫描新生成的二维码。"
          : "请先登录，再扫描电脑上 /phone 生成的二维码。",
        loggedIn ? null : signinHref(),
      );
      return;
    }
    let res;
    try {
      keys = generateKeyPair();
      res = await fetch("/api/phone/pair/claim", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          token: pairing.token,
          phone_pub_b64: b64urlEncode(keys.publicKey),
          version: PAIR_VERSION,
        }),
      });
    } catch {
      gate("配对连接失败，请在电脑上重新打开 /phone 并扫码。", null);
      return;
    }
    if (!res.ok) {
      let code = "";
      try {
        code = (await res.json()).error || "";
      } catch {}
      if (code === "phone_pair_update") gate(UPDATE_PROMPT, null);
      else if (code === "phone_pair_used") gate("这个二维码已经用过了，请在电脑上重新 /phone。", null);
      else if (code === "phone_pair_expired") gate("二维码已过期，请在电脑上重新 /phone。", null);
      else if (res.status === 401) gate("登录已过期，请重新登录后再扫码。", signinHref());
      else gate("配对失败，请回到电脑重新 /phone。", null);
      return;
    }
    try {
      const data = await res.json();
      if (data.version !== PAIR_VERSION) {
        gate(UPDATE_PROMPT, null);
        return;
      }
      const desktopPub = b64urlDecode(data.desktop_pub);
      if (typeof data.pair_id !== "string" || !data.pair_id || desktopPub.length !== 32) {
        throw new Error("invalid pairing response");
      }
      if (app.stopped) return;
      app.pairId = data.pair_id;
      app.desktopPub = desktopPub;
      app.keys = keys;
      app.pairingKey = pairing.key;
    } catch {
      gate("配对失败，请回到电脑重新 /phone。", null);
      return;
    }
    byId("gate").hidden = true;
    byId("app").hidden = false;
    renderDoc();
    connect();
  } finally {
    if (app.pairingKey !== pairing?.key) pairing?.key?.fill(0);
    if (app.keys !== keys) keys?.privateKey.fill(0);
  }
}

function connect() {
  if (app.stopped) return;
  const proto = location.protocol === "https:" ? "wss:" : "ws:";
  const ws = new WebSocket(proto + "//" + location.host + "/api/phone/watch/" + encodeURIComponent(app.pairId));
  app.ws = ws;
  connection("连接中…");
  ws.onopen = () => {
    app.retry = 0;
    connection("已连接");
    banner("");
    ws.send(JSON.stringify({ t: "resume", after_seq: app.lastSeq }));
    retryOutbox();
    clearInterval(app.pinger);
    app.pinger = setInterval(() => {
      if (ws.readyState === 1) ws.send('{"t":"ping"}');
    }, 25000);
  };
  ws.onmessage = (ev) => onMessage(ws, ev.data);
  ws.onclose = (ev) => {
    clearInterval(app.pinger);
    if (app.ws !== ws || app.stopped) return;
    app.awaiting = false;
    app.awaitingId = "";
    app.awaitingParts = null;
    app.buffer.clear();
    clearTimeout(app.resyncTimer);
    if (ev.code === 4003) {
      stop(ev.reason === "revoked" ? "已在电脑上断开手机连接。" : "连接已过期，请在电脑上重新打开手机继续。");
      return;
    }
    if (ev.code === 1006 && app.retry >= 4) {
      stop("连接不上电脑，可能已在电脑上断开，请在电脑上重新 /phone。");
      return;
    }
    connection("已断开");
    banner("与电脑的连接断开了，正在重连…");
    scheduleReconnect();
  };
  ws.onerror = () => {};
}

function scheduleReconnect() {
  const delays = [1000, 2000, 4000, 8000, 15000];
  const delay = delays[Math.min(app.retry, delays.length - 1)];
  app.retry += 1;
  clearTimeout(app.timer);
  app.timer = setTimeout(connect, delay);
}

function stop(text) {
  app.stopped = true;
  app.pairingKey?.fill(0);
  app.pairingKey = null;
  app.keys?.privateKey.fill(0);
  app.keys = null;
  clearTimeout(app.resyncTimer);
  clearInterval(app.pinger);
  clearTimeout(app.timer);
  if (app.ws && app.ws.readyState <= 1) app.ws.close();
  connection("已断开");
  banner(text);
  byId("compose").hidden = true;
}

function ack(ws) {
  if (ws.readyState === 1) ws.send(JSON.stringify({ t: "ack", seq: app.lastSeq }));
}

let draining = false;
async function drain(ws) {
  if (draining) return;
  draining = true;
  try {
    while (app.buffer.has(app.lastSeq + 1)) {
      const seq = app.lastSeq + 1;
      const msg = app.buffer.get(seq);
      if (!Number.isSafeInteger(msg.seq) || msg.seq <= 0 || !msg.envelope || msg.envelope.aad_seq !== seq) {
        app.buffer.clear();
        app.awaiting = true;
        armResync(ws);
        banner("收到一条无法校验的消息，正在重新同步。");
        return;
      }
      let payload;
      try {
        const plain = await open(app.keys.privateKey, app.keys.publicKey, app.pairingKey, DESKTOP_TO_PHONE, app.pairId, msg.envelope, seq);
        payload = JSON.parse(decoder.decode(plain));
      } catch {
        app.buffer.clear();
        app.awaiting = true;
        armResync(ws);
        banner("收到一条无法解密的消息，正在重新同步。");
        return;
      }
      if (app.stopped) return;
      if (handlePayload(payload)) banner("");
      app.buffer.delete(seq);
      app.lastSeq = seq;
      ack(ws);
    }
  } finally {
    draining = false;
  }
}

function onMessage(ws, data) {
  if (app.stopped || app.ws !== ws) return;
  let msg;
  try {
    msg = JSON.parse(data);
  } catch {
    return;
  }
  if (msg.t === "pong") return;
  if (msg.t === "offline") {
    banner("电脑端离线，重连后继续。");
    return;
  }
  if (msg.t === "revoked") {
    stop("已在电脑上断开手机连接。");
    return;
  }
  if (msg.t === "event") {
    if (!Number.isSafeInteger(msg.seq) || msg.seq <= 0) return;
    if (msg.seq <= app.lastSeq) {
      ack(ws);
      return;
    }
    if (app.awaiting) {
      acceptAwaiting(ws, msg);
      return;
    }
    app.buffer.set(msg.seq, msg);
    if (app.buffer.size > 256) {
      app.buffer.clear();
      app.awaiting = true;
      armResync(ws);
      return;
    }
    if (msg.seq > app.lastSeq + 1) {
      app.buffer.clear();
      app.awaiting = true;
      armResync(ws);
      return;
    }
    return drain(ws);
  }
}

function armResync(ws) {
  resync(ws);
  clearTimeout(app.resyncTimer);
  app.resyncTimer = setTimeout(() => {
    if (app.awaiting && app.ws === ws && ws.readyState === 1) armResync(ws);
  }, 3000);
}

function resync(ws) {
  if (ws.readyState === 1) ws.send(JSON.stringify({ t: "resync", after_seq: app.lastSeq }));
}

async function acceptAwaiting(ws, msg) {
  if (!msg.envelope || msg.envelope.aad_seq !== msg.seq) return;
  let payload;
  try {
    const plain = await open(app.keys.privateKey, app.keys.publicKey, app.pairingKey, DESKTOP_TO_PHONE, app.pairId, msg.envelope, msg.seq);
    payload = JSON.parse(decoder.decode(plain));
  } catch {
    return;
  }
  if (app.stopped || !payload || payload.type !== "snapshot-part") return;
  if (
    typeof payload.id !== "string" ||
    !payload.id ||
    typeof payload.index !== "number" ||
    typeof payload.total !== "number" ||
    typeof payload.data !== "string" ||
    payload.total < 1 ||
    payload.total > 64 ||
    payload.index < 0 ||
    payload.index >= payload.total
  ) {
    return;
  }
  if (app.awaitingId !== payload.id) {
    app.awaitingId = payload.id;
    app.awaitingParts = { total: payload.total, list: new Array(payload.total), last: msg.seq };
  }
  const entry = app.awaitingParts;
  if (!entry || entry.total !== payload.total) return;
  entry.list[payload.index] = payload.data;
  entry.last = Math.max(entry.last, msg.seq);
  if (!entry.list.every((piece) => typeof piece === "string")) return;
  let doc;
  try {
    doc = JSON.parse(entry.list.join(""));
  } catch {
    return;
  }
  app.awaiting = false;
  app.awaitingId = "";
  app.awaitingParts = null;
  clearTimeout(app.resyncTimer);
  app.buffer.clear();
  app.parts.clear();
  app.lastSeq = entry.last;
  applyPatch(doc);
  banner("");
  ack(ws);
  retryOutbox();
}

function handlePayload(payload) {
  if (!payload || typeof payload !== "object") return false;
  if (payload.type === "snapshot-part") {
    collectPart(payload);
    return false;
  }
  if (payload.type === "error" || payload.type === "unsupported") {
    const approval = payload.client_id ? app.clientToApproval.get(payload.client_id) : null;
    if (approval) {
      app.approvalState.set(approval, "error:" + (payload.message || "电脑端处理不了这条操作。"));
      app.clientToApproval.delete(payload.client_id);
      app.approvalEntries.delete(approval);
      renderDoc();
    }
    banner(payload.message || "电脑端处理不了这条操作。");
    return false;
  }
  applyPatch(payload);
  return true;
}

function collectPart(part) {
  if (
    typeof part.id !== "string" ||
    !part.id ||
    typeof part.index !== "number" ||
    typeof part.total !== "number" ||
    typeof part.data !== "string" ||
    part.total < 1 ||
    part.total > 64 ||
    part.index < 0 ||
    part.index >= part.total ||
    part.data.length > 64 * 1024
  ) {
    return;
  }
  if (app.partId !== part.id) {
    app.partId = part.id;
    app.parts.clear();
  }
  let entry = app.parts.get(part.id);
  if (!entry) entry = { total: part.total, list: new Array(part.total) };
  if (entry.total !== part.total) return;
  if (typeof entry.list[part.index] === "string" && entry.list[part.index] !== part.data) return;
  entry.list[part.index] = part.data;
  app.parts.set(part.id, entry);
  if (entry.list.every((piece) => typeof piece === "string")) {
    app.parts.delete(part.id);
    app.partId = "";
    try {
      applyPatch(JSON.parse(entry.list.join("")));
    } catch {
      banner("快照解析失败。");
    }
  }
}

function applyPatch(patch) {
  for (const key of FIELDS) {
    if (Object.prototype.hasOwnProperty.call(patch, key)) app.doc[key] = patch[key];
  }
  if (Array.isArray(patch.messages)) {
    const seen = new Set(patch.messages.filter((m) => m && m.role === "user").map((m) => m.text));
    app.outgoing = app.outgoing.filter((o) => !seen.has(o.text));
  }
  pruneApprovals();
  renderDoc();
}

function pruneApprovals() {
  const ids = new Set((app.doc.approvals || []).map((item) => item && item.id));
  for (const [id, pending] of [...app.approvalEntries]) {
    if (!ids.has(id)) {
      app.approvalEntries.delete(id);
      app.clientToApproval.delete(pending.entry.client_id);
      dropOutbox(pending.entry);
    }
  }
  for (const [clientId, id] of [...app.clientToApproval]) {
    if (!ids.has(id)) app.clientToApproval.delete(clientId);
  }
  for (const id of [...app.approvalState.keys()]) {
    if (!ids.has(id)) app.approvalState.delete(id);
  }
}

function renderDoc() {
  const doc = app.doc;
  byId("title").textContent = doc.title || "当前对话";
  const bits = [];
  if (doc.state) {
    bits.push(doc.state === "busy" ? "正在执行" : doc.state === "waiting" ? "等你确认" : doc.state === "idle" ? "空闲" : doc.state);
  }
  if (doc.model) bits.push(doc.model);
  if (doc.permission) bits.push(doc.permission);
  byId("meta").textContent = bits.join(" · ");
  renderMessages(doc.messages || []);
  renderTodos(doc.todos || []);
  renderTools(doc.tools || []);
  renderApprovals(doc.approvals || []);
}

function messageEl(m) {
  const el = document.createElement("article");
  el.className = "msg " + (m.role === "user" ? "user" : m.role === "assistant" ? "assistant" : "note");
  const who = document.createElement("span");
  who.className = "who";
  who.textContent = ROLE.get(m.role) || (typeof m.role === "string" ? m.role : "");
  const body = document.createElement("div");
  body.className = "text";
  body.textContent = typeof m.text === "string" ? m.text : "";
  el.append(who, body);
  return el;
}

function outgoingEl(o) {
  const el = document.createElement("article");
  el.className = "msg user outgoing";
  const who = document.createElement("span");
  who.className = "who";
  who.textContent = "你";
  const body = document.createElement("div");
  body.className = "text";
  body.textContent = o.text;
  const tag = document.createElement("span");
  tag.className = "tag";
  tag.textContent = o.state;
  el.append(who, body, tag);
  return el;
}

function renderMessages(messages) {
  const box = byId("messages");
  box.replaceChildren();
  for (const m of messages) {
    if (m && typeof m === "object") box.append(messageEl(m));
  }
  for (const o of app.outgoing) box.append(outgoingEl(o));
  if (document.body.scrollHeight) window.scrollTo(0, document.body.scrollHeight);
}

function renderTodos(todos) {
  byId("todos").hidden = todos.length === 0;
  const list = byId("todo-list");
  list.replaceChildren();
  for (const todo of todos) {
    const li = document.createElement("li");
    const text = typeof todo === "string" ? todo : todo && todo.text ? todo.text : "";
    li.className = todo && todo.done ? "done" : "";
    li.textContent = text;
    list.append(li);
  }
}

function renderTools(tools) {
  byId("tools").hidden = tools.length === 0;
  const list = byId("tool-list");
  list.replaceChildren();
  for (const tool of tools) {
    const li = document.createElement("li");
    li.textContent = (tool && tool.title ? tool.title : "") + (tool && tool.state ? " · " + tool.state : "");
    list.append(li);
  }
}

function renderApprovals(approvals) {
  byId("approvals").hidden = approvals.length === 0;
  const list = byId("approval-list");
  list.replaceChildren();
  for (const item of approvals) {
    const card = document.createElement("div");
    card.className = "approval";
    const title = document.createElement("strong");
    title.textContent = item.tool || "需要确认";
    const detail = document.createElement("p");
    detail.textContent = item.detail || "";
    card.append(title, detail);
    if (item.local) {
      const note = document.createElement("p");
      note.className = "note";
      note.textContent = "这项只能在电脑上确认。";
      card.append(note);
      list.append(card);
      continue;
    }
    const state = app.approvalState.get(item.id) || "";
    const locked = state === "sending";
    if (item.allow_once) {
      const allow = document.createElement("button");
      allow.type = "button";
      allow.className = "primary";
      allow.textContent = "允许这一次";
      allow.disabled = locked;
      allow.onclick = () => decide(item.id, "allow_once", card);
      card.append(allow);
    }
    if (item.allow_ticket) {
      const ticket = document.createElement("button");
      ticket.type = "button";
      ticket.textContent = "总是允许";
      ticket.disabled = locked;
      ticket.onclick = () => decide(item.id, "allow_ticket", card);
      card.append(ticket);
    }
    if (!item.allow_once && !item.allow_ticket) {
      const note = document.createElement("p");
      note.className = "note";
      note.textContent = "这项只能在电脑上确认。";
      card.append(note);
    }
    if (state.startsWith("error:")) {
      const note = document.createElement("p");
      note.className = "note";
      note.textContent = state.slice(6);
      card.append(note);
    }
    if (state === "sent") {
      const note = document.createElement("p");
      note.className = "note";
      note.textContent = "已发给电脑，等待确认。";
      card.append(note);
    }
    const deny = document.createElement("button");
    deny.type = "button";
    deny.textContent = "拒绝";
    deny.disabled = locked;
    deny.onclick = () => decide(item.id, "deny", card);
    card.append(deny);
    list.append(card);
  }
}

async function decide(id, decision, card) {
  for (const button of card.querySelectorAll("button")) button.disabled = true;
  let pending = app.approvalEntries.get(id);
  if (pending && pending.decision !== decision) {
    dropOutbox(pending.entry);
    app.clientToApproval.delete(pending.entry.client_id);
    app.approvalEntries.delete(id);
    pending = null;
  }
  let entry;
  if (pending) {
    entry = pending.entry;
    entry.result = null;
    app.clientToApproval.set(entry.client_id, id);
    if (!app.outbox.includes(entry)) {
      entry.seq = ++app.cmdSeq;
      app.outbox.push(entry);
      app.outbox.sort((a, b) => a.seq - b.seq);
    }
  } else {
    const body = { type: "approve", approval_id: id, decision };
    if (decision === "deny") body.reason = "在手机上拒绝";
    entry = enqueueCommand("approve", body);
    app.approvalEntries.set(id, { entry, decision });
    app.clientToApproval.set(entry.client_id, id);
  }
  app.approvalState.set(id, "sending");
  renderDoc();
  wakeOutbox();
  const result = await waitEntry(entry);
  if (!result.ok) {
    if (result.error === "network") {
      app.approvalState.set(id, "error:网络断开，审批已保留，重连后会重试。");
      banner("网络断开，审批已保留，重连后会重试。");
    }
    renderDoc();
    return;
  }
  renderDoc();
  banner("已发给电脑，等待结果。");
}

function enqueueCommand(kind, body) {
  const entry = { client_id: newClientId(), seq: ++app.cmdSeq, kind, body, result: null, waiters: [] };
  app.outbox.push(entry);
  return entry;
}

function waitEntry(entry) {
  if (entry.result) return Promise.resolve(entry.result);
  return new Promise((resolve) => entry.waiters.push(resolve));
}

function settleEntry(entry, result) {
  entry.result = result;
  const approval = app.clientToApproval.get(entry.client_id);
  if (approval && result.ok) {
    app.approvalState.set(approval, "sent");
  } else if (approval && result.error !== "network") {
    app.approvalState.set(approval, "error:确认没有发出去，请重试。");
    app.clientToApproval.delete(entry.client_id);
  }
  for (const resolve of entry.waiters.splice(0)) resolve(result);
}

function dropOutbox(entry) {
  const index = app.outbox.indexOf(entry);
  if (index >= 0) app.outbox.splice(index, 1);
}

async function deliver(entry) {
  let envelope;
  try {
    envelope = await seal(
      app.pairingKey,
      app.desktopPub,
      PHONE_TO_DESKTOP,
      app.pairId,
      entry.seq,
      encoder.encode(JSON.stringify(entry.body)),
    );
  } catch {
    return { ok: false, error: "local" };
  }
  try {
    if (app.stopped) return { ok: false, error: "local" };
    const res = await fetch("/api/phone/send", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        pair_id: app.pairId,
        client_id: entry.client_id,
        seq: entry.seq,
        kind: entry.kind,
        envelope,
      }),
    });
    if (res.status === 409) return { ok: false, error: "phone_seq" };
    if (!res.ok) return { ok: false, error: String(res.status) };
    const data = await res.json();
    return { ok: !!data.ok, offline: !!data.offline, seq: data.seq };
  } catch {
    return { ok: false, error: "network" };
  }
}

let outboxPumping = false;

function wakeOutbox() {
  if (outboxPumping) return;
  outboxPumping = true;
  pumpOutbox()
    .catch(() => {})
    .finally(() => {
      outboxPumping = false;
    });
}

async function pumpOutbox() {
  while (app.outbox.length) {
    const entry = app.outbox[0];
    const result = await deliver(entry);
    if (result.error === "phone_seq" && (entry.seqRetries = (entry.seqRetries || 0) + 1) <= 64) {
      app.cmdSeq = entry.seq + 1;
      entry.seq = app.cmdSeq;
      app.outbox.sort((a, b) => a.seq - b.seq);
      continue;
    }
    settleEntry(entry, result);
    if (result.ok) {
      dropOutbox(entry);
      continue;
    }
    if (result.error === "network") break;
    dropOutbox(entry);
  }
}

async function sendCommand(kind, body) {
  const entry = enqueueCommand(kind, body);
  wakeOutbox();
  return waitEntry(entry);
}

function retryOutbox() {
  wakeOutbox();
}

byId("compose").addEventListener("submit", async (event) => {
  event.preventDefault();
  const input = byId("input");
  const text = input.value.trim();
  if (!text) return;
  input.value = "";
  const out = { text, state: "发送中…" };
  app.outgoing.push(out);
  renderDoc();
  const result = await sendCommand("send", { type: "send", text });
  out.state = result.ok
    ? result.offline
      ? "已排队，等电脑上线"
      : "已发送"
    : result.error === "network"
      ? "未发送，重连后重试"
      : "未发送";
  renderDoc();
});

byId("stop").addEventListener("click", async () => {
  const result = await sendCommand("stop", { type: "stop" });
  banner(result.ok ? (result.offline ? "停止已排队，等电脑上线。" : "已发送停止。") : "停止没有发出去，请重试。");
});

window.addEventListener("pagehide", () => stop("请在电脑上重新打开 /phone 并扫码。"));

boot();
