// A result is fetched on demand and only ever rendered as plain text. The
// modal, the conversation and all other windows have distinct lifetimes.
'use strict';
function setupProjectReply({$, request, disconnect, current}) {
  const dialog = $('#project-reply'), body = $('#reply-body');
  let reading = null;
  function close() {
    reading = null;
    for (const el of [body, $('#reply-id'), $('#reply-job')]) el.replaceChildren();
    dialog.close();
  }
  function update(view) {
    if (!reading) return;
    const row = view.portfolio.tickets.find(t => t.id === reading.id);
    if (!row || row.outdated || row.state !== 'accepted' || row.receipt?.runId !== reading.runId ||
        !view.execution?.projects.includes(row.project) || view.revision !== reading.revision) close();
  }
  async function open(row) {
    if (reading || !current()?.execution?.projects.includes(row.project)) return;
    const query = {id:row.id, runId:row.receipt.runId, revision:current().revision};
    reading = query;
    $('#reply-job').textContent = row.project + ' · ' + row.objective;
    body.textContent = '正在核对项目回执…';
    dialog.showModal();
    try {
      const response = await request('project-result',query);
      if (reading !== query) return;
      if (response.status === 401) return disconnect();
      if (!response.ok) throw new Error();
      const reply = await response.json();
      if (reading !== query) return;
      if (reply.id !== query.id || reply.runId !== query.runId || reply.project !== row.project) throw new Error();
      body.textContent = reply.text;
      body.scrollTop = 0;
      $('#reply-id').textContent = 'Work ' + reply.workId + ' · Run ' + reply.runId +
        (reply.truncated ? ' · 答复已截断' : '');
    } catch {
      if (reading === query) body.textContent = '暂时无法查看原答复。旧记录可能没有保存答复。请先确认项目空闲、原委托和验收记录仍然有效。';
    }
  }
  $('#reply-close').onclick = close;
  dialog.oncancel = close;
  return {open,close,update};
}
