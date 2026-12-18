// Separate, single-use approval of a local brief or an account-channel offer.
// Neither polling nor the ordinary project list carries the unsent fields.
'use strict';
function setupBrief({$, node, request, refresh, disconnect, current, warn}) {
  const dialog = $('#draft'), button = $('#draft-review'), content = $('#draft-content');
  const localDetail = $('#draft-detail').textContent, result = $('#draft-result');
  let preview = null, busy = false;

  function close() {
    preview = null;
    content.replaceChildren();
    $('#draft-title').textContent = '哪些内容可以交给项目？';
    $('#draft-detail').textContent = localDetail;
    dialog.close();
  }
  function clear() {
    close();
    busy = false;
    button.hidden = true;
    result.hidden = true;
    result.textContent = '';
  }
  function update(view) {
    const available = view?.draft && view.pending == null;
    if (available || view?.pending != null) result.hidden = true;
    button.textContent = view?.deviceDraft ? '核对跨设备提议' : '用过个人记忆，先核对委托草稿';
    button.hidden = !available;
    if (!available || preview?.revision !== view.revision) close();
    button.disabled = busy;
    $('#draft-discard').disabled = busy || !preview;
    $('#draft-send').disabled = busy || !preview || (preview.remote && !view?.deviceHandoffs);
  }
  function show(data, revision) {
    const remote = !!data.device;
    if (remote) {
      $('#draft-title').textContent = '把这份提议发到账号频道？';
      $('#draft-detail').textContent = current().view.deviceHandoffs
        ? '账号服务和有权读取频道的设备都能看到下列文字。目标设备需要另行核对和接单。'
        : '本次链接只能核对。需要发送时，用 kiana work --web --device-handoffs 重新启动并重新提出要求。';
    }
    $('#draft-send').textContent = remote ? '发到账号频道' : '加入项目清单';
    const label = remote ? '设备 ' + data.device + ' · 项目 ' : '项目 · ';
    content.replaceChildren(node('strong', label + data.project), node('p', data.objective));
    for (const check of data.checks) content.append(node('p', '验收 · ' + check));
    for (const id of data.after) content.append(node('p', '等待 · ' + id));
    preview = {key:data.key,revision,remote};
    dialog.showModal();
    content.scrollTop = 0;
  }
  async function act(action) {
    const {connection, view} = current();
    if (busy || !view?.draft || view.pending != null || (action !== 'preview' && !preview)) return;
    const payload = action === 'preview' ? {action,revision:view.revision} :
      {action,key:preview.key,revision:preview.revision};
    busy = true;
    warn('');
    update(view);
    try {
      const response = await request('brief', payload);
      if (current().connection !== connection) return;
      if (response.status === 401) return disconnect();
      if (response.status === 409) {
        close();
        warn('草稿、个人记忆或项目已变化，请重新核对。');
      } else if (!response.ok) {
        throw new Error();
      } else if (action === 'preview') {
        const data = await response.json();
        const now = current();
        if (connection === now.connection && view.revision === now.view?.revision && now.view.draft) {
          show(data, view.revision);
        }
      } else if (action === 'share') {
        const data = await response.json();
        if (current().connection !== connection) return;
        close();
        result.textContent = '频道已收到提议 ' + data.id + '。等待对方接收，可在“跨设备提议”查看回报。';
        result.hidden = false;
      } else {
        close();
      }
    } catch {
      if (current().connection === connection) {
        close();
        warn(action === 'share' ? '未确认发送。先查看“跨设备提议”，以免重复发送。'
          : '没有取得草稿处理结果，请先刷新并核对项目清单。');
      }
    } finally {
      if (current().connection === connection) {
        await refresh();
        if (current().connection === connection) {
          busy = false;
          update(current().view);
        }
      }
    }
  }
  button.onclick = () => act('preview');
  $('#draft-close').onclick = close;
  dialog.oncancel = close;
  $('#draft-send').onclick = () => act(preview?.remote ? 'share' : 'send');
  $('#draft-discard').onclick = () => act('discard');
  return {update,clear};
}
