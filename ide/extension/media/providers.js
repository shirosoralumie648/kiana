'use strict';
// No secrets in webview state, drafts or DOM attributes. Only the extension
// can talk to the loopback Host. Sequence numbers discard stale replies.
function providerEditor($, post) {
  let seq = 0,
    pending = false,
    busy = false,
    data,
    selected;
  function sync() {
    // A details element opens before its toggle handler runs. Do not show
    // stale inputs or accept typing until the first successful catalog reply.
    $('upstreamFields').hidden = !data;
    $('upstreamFields').disabled = !data || pending || busy;
  }
  function submit(op, values = {}) {
    if (pending || busy) return;
    pending = true;
    sync();
    $('catalogStatus').textContent = op === 'discover' ? '正在查询上游…' : '正在读取或保存配置…';
    post('providers', { seq: ++seq, op, ...values });
  }
  function clear() {
    seq++;
    pending = false;
    data = selected = undefined;
    $('secret').value = '';
    $('upstream').open = false;
    $('catalogStatus').textContent = '';
    sync();
  }
  function auth() {
    const kind = $('auth').value;
    const key = kind === 'key';
    $('secret').value = '';
    $('secret').type = key ? 'password' : 'text';
    $('secretLabel').hidden = !key && kind !== 'env';
    $('secretTitle').textContent = key ? 'API 密钥' : '环境变量名';
    $('authHint').textContent = key
      ? '密钥由本机 Host 保存到个人 models.json。也可选择环境变量。'
      : kind === 'env'
        ? '只填写变量名，Host 需要能读取这个变量。'
        : kind === 'keep'
          ? '更换地址时请重新选择认证方式。'
          : '仅用于无需凭据的接口。';
  }
  function options(node, entries, empty, value) {
    node.replaceChildren(new Option(empty, ''), ...entries.map(([id, label]) => new Option(label, id)));
    node.value = value || '';
    if (node.selectedIndex < 0) node.selectedIndex = 0;
  }
  function showModel() {
    const m = data?.models.find((m) => m.id === $('modelList').value);
    $('modelId').value = m?.id || '';
    $('modelId').readOnly = !!m;
    $('modelName').value = m?.displayName || '';
    $('modelApi').value = m?.api || '';
    $('contextWindow').value = m?.contextWindow || '';
    $('maxOutputTokens').value = m?.maxOutputTokens || '';
    $('reasoning').value = String(m?.reasoning ?? '');
  }
  function update(message) {
    if (!pending || seq !== message.seq || !$('upstream').open) return;
    pending = false;
    $('catalogStatus').textContent = message.notice;
    if (message.failed) {
      $('providerList').value = selected?.id || '';
      sync();
      return;
    }
    data = message;
    selected = data.providers.find((p) => p.id === data.id);
    options(
      $('providerList'),
      data.providers.map((p) => [p.id, p.label === p.id ? p.id : p.label + ' · ' + p.id]),
      '＋ 添加上游',
      data.id,
    );
    $('providerId').value = selected?.id || '';
    $('providerId').readOnly = !!selected;
    $('providerName').value = selected?.label || '';
    $('providerApi').value = selected?.api || 'openai-completions';
    $('baseUrl').value = selected?.baseUrl || '';
    $('discovery').checked = selected?.discoverModels ?? true;
    $('auth').options[0].disabled = !selected;
    $('auth').options[0].textContent = selected?.hasCredential ? '保留现有凭据' : '保留现有配置';
    $('auth').value = selected ? 'keep' : 'key';
    auth();
    $('discover').disabled = !selected?.discoverModels;
    $('perModel').hidden = !selected;
    options(
      $('modelList'),
      data.models.map((m) => [
        m.id,
        m.displayName && m.displayName !== m.id ? m.displayName + ' · ' + m.id : m.id,
      ]),
      '＋ 手动添加模型',
      data.model || data.models[0]?.id,
    );
    showModel();
    sync();
    if (message.notice) $('catalogStatus').scrollIntoView({ block: 'nearest' });
  }
  $('upstream').ontoggle = () => {
    if (!$('upstream').open) return clear();
    if (busy) {
      $('catalogStatus').textContent = 'Host 就绪且当前任务结束后会自动读取配置。';
      return;
    }
    submit('list', { id: '' });
  };
  $('providerList').onchange = () => {
    $('secret').value = '';
    submit('list', { id: $('providerList').value });
  };
  $('modelList').onchange = showModel;
  $('auth').onchange = auth;
  $('saveProvider').onclick = () => {
    if (!['providerId', 'providerApi', 'baseUrl'].every((id) => $(id).reportValidity())) return;
    const id = $('providerId').value.trim();
    const secret = $('secret').value;
    $('secret').value = '';
    submit(selected ? 'update' : 'create', {
      id,
      name: $('providerName').value.trim() || id,
      baseUrl: $('baseUrl').value,
      api: $('providerApi').value,
      auth: $('auth').value,
      secret,
      discover: $('discovery').checked,
    });
  };
  $('discover').onclick = () => submit('discover', { id: selected.id });
  function saveModel(activate) {
    if (!['modelId', 'contextWindow', 'maxOutputTokens'].every((id) => $(id).reportValidity())) return;
    submit('model', {
      id: selected.id,
      model: $('modelId').value,
      label: $('modelName').value,
      api: $('modelApi').value,
      contextWindow: Number($('contextWindow').value) || null,
      maxOutputTokens: Number($('maxOutputTokens').value) || null,
      reasoning: $('reasoning').value === '' ? null : $('reasoning').value === 'true',
      activate,
    });
  }
  $('saveModel').onclick = () => saveModel(false);
  $('useModel').onclick = () => saveModel(true);
  return {
    clear,
    update,
    state(disabled) {
      const previous = busy;
      busy = !!disabled;
      if (busy && !previous) return clear();
      if (!busy && previous && $('upstream').open) return submit('list', { id: '' });
      sync();
    },
  };
}
