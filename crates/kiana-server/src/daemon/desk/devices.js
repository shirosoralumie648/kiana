// Only a deliberate click reads the account. A button submits one review key,
// never a command, a replacement project or text to be posted verbatim.
'use strict';
function setupDevices({$, node, request, refresh, disconnect, states, checks, current, draft, composing}) {
  const dialog = $('#remote'), hint = $('#remote-hint'), body = $('#reports');
  const tabs = $('#device-tabs'), incoming = $('#incoming-tab'), sent = $('#sent-tab');
  const summarize = $('#summarize-remote');
  let serial = 0, busy = false, preview = null;
  function close() {
    serial++;
    preview = null;
    dialog.close();
    hint.textContent = '';
    body.replaceChildren();
    summarize.hidden = true;
    busy = false;
  }
  function update(view) {
    if (!view?.channel) return close();
    tabs.hidden = !view.deviceHandoffs;
    incoming.disabled = view.pending != null || busy;
    sent.disabled = busy;
    summarize.disabled = busy || view.pending != null;
    if (preview !== null && preview !== view.revision && !busy) {
      body.textContent = '工作台已更新。点“发给本机的”重新核对。';
      preview = null;
    }
  }
  function card(item) {
    const box = node('section',undefined,'job');
    box.append(node('strong',item.source + ' → ' + item.project), node('p',item.objective));
    for (const line of item.checks) box.append(node('p','验收 · ' + line));
    box.append(node('small',item.id));
    if (!item.key) {
      box.append(node('p', item.received ? '已接收，历史记录已移出本机清单。' : '先在目标项目用 kiana work link 登记这个别名。'));
      return box;
    }
    const status = item.report;
    if (status) {
      const parts = [states[status.state] || status.state];
      if (status.outdated) parts.push('已过期');
      if (status.phase != null) parts.push('阶段 ' + status.phase);
      if (status.evidence != null) parts.push(status.evidence + ' 条证据');
      if (status.revision != null) parts.push('账本 v' + status.revision);
      if (status.checks) parts.push('检查' + (checks[status.checks] || status.checks));
      box.append(node('p','本机状态 · ' + parts.join(' · ')));
    }
    const action = node('button',status ? '核对回报' : '核对并接收');
    action.onclick = () => {
      const detail = status
        ? '将编号、项目和上述状态发到账号频道。账号服务和有权读取频道的设备均可见。目标及验收条件不会随回报再次发送。'
        : '将上述目标和验收条件加入本机项目清单。接单需另行确认。';
      const yes = node('button',status ? '确认分享状态' : '确认加入清单');
      const no = node('button','取消');
      const choice = node('div',undefined,'device-choice');
      choice.append(node('p',detail),no,yes);
      no.onclick = () => choice.replaceWith(action);
      yes.onclick = () => confirm(status ? 'report' : 'receive',item.key);
      action.replaceWith(choice);
      yes.scrollIntoView({block:'nearest'});
    };
    box.append(action);
    return box;
  }
  async function read(inbox) {
    const {view} = current();
    if (!view?.channel || busy || (inbox && (!view.deviceHandoffs || view.pending != null))) return;
    const turn = ++serial;
    preview = null;
    busy = true;
    summarize.hidden = true;
    update(view);
    if (!dialog.open) dialog.showModal();
    sent.setAttribute('aria-pressed',String(!inbox));
    incoming.setAttribute('aria-pressed',String(inbox));
    hint.textContent = inbox ? '只显示最近发给本设备的提议。请核对来源、目标和条件。操作两分钟内有效。'
      : '下方是设备自报，验收以现场账本为准。汇总只填入草稿。发送后，当前模型会收到最多 6 项编号、设备、项目及状态，不含提议正文。';
    body.textContent = '正在查询账号频道…';
    try {
      const response = inbox ? await request('devices',{action:'preview',revision:view.revision})
        : await request('outbox');
      if (turn !== serial) return;
      if (response.status === 401) return disconnect();
      if (!response.ok) throw new Error();
      const data = await response.json();
      if (turn !== serial) return;
      if (inbox) {
        preview = view.revision;
        body.replaceChildren(...data.offers.map(card));
        if (!data.offers.length) body.textContent = '最近没有发给本机的提议。';
        update(current().view);
      } else {
        body.textContent = data.text;
        summarize.hidden = false;
      }
      body.scrollTop = 0;
    } catch {
      if (turn === serial) body.textContent = '没有读到频道。请核对连接，等工作台空闲后再试。';
    } finally {
      if (turn === serial) {
        busy = false;
        update(current().view);
      }
    }
  }
  async function confirm(action,key) {
    if (busy || preview == null || preview !== current().view?.revision) return;
    const turn = ++serial;
    const revision = preview;
    preview = null;
    busy = true;
    update(current().view);
    body.textContent = '正在核对频道和项目…';
    const report = action === 'report';
    try {
      const response = await request('devices',{action,key,revision});
      if (turn !== serial) return;
      if (response.status === 401) return disconnect();
      if (!response.ok) throw new Error();
      body.textContent = report ? '已分享状态摘要。' : '已加入本机清单，尚未接单。';
    } catch {
      if (turn === serial) body.textContent = report
        ? '未确认分享。请先核对频道记录。' : '未确认接收。请核对本机清单和当前项目，重新查看提议。';
    } finally {
      if (turn === serial) {
        busy = false;
        update(current().view);
        await refresh();
      }
    }
  }
  $('#close-remote').onclick = close;
  summarize.onclick = () => {
    if (busy || summarize.hidden || current().view?.pending != null) return;
    if (composing()) {
      hint.textContent = '聊天框还有文字，请先处理原来的草稿。';
      return;
    }
    close();
    draft('设备进展');
  };
  dialog.oncancel = close;
  $('#outbox').onclick = sent.onclick = () => read(false);
  incoming.onclick = () => read(true);
  return {close,update};
}
