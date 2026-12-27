'use strict';

const RECORD_CATEGORY_LABEL = {
  read: '读取',
  write: '写入',
  delete: '删除',
  rename: '重命名',
  command: '命令',
  network: '网络',
  app: '后台',
  approval: '审批',
  subagent: '子代理',
  model: '模型',
  other: '其他',
};

const RECORD_STATUS_LABEL = { ok: '完成', failed: '失败', denied: '拒绝', pending: '等待' };

function recordPanel(root, notice, post) {
  let state;
  let open = false;
  let view = 'key';
  let category = 'all';
  let query = '';
  let searchFocus = null;
  let limit = 200;
  const expanded = new Set();
  const originals = new Map();
  const more = new Map();

  const el = (tag, text, cls) => {
    const item = document.createElement(tag);
    if (text !== undefined) item.textContent = text;
    if (cls) item.className = cls;
    return item;
  };
  const button = (label, onclick, cls) => {
    const item = el('button', label, cls || '');
    item.type = 'button';
    item.onclick = onclick;
    return item;
  };

  function pretty(value) {
    try {
      return JSON.stringify(value, null, 2);
    } catch {
      return String(value);
    }
  }

  function renderNotice() {
    if (state && state.error) {
      notice.hidden = true;
      notice.textContent = '';
      return;
    }
    const checks = state && state.claimChecks ? state.claimChecks : [];
    const bad = checks.filter((item) => item.verdict === 'mismatch');
    if (!bad.length) {
      notice.hidden = true;
      notice.textContent = '';
      return;
    }
    notice.hidden = false;
    notice.textContent = '';
    notice.append(el('strong', '回复和记录对不上（' + bad.length + ' 条）'));
    for (const item of bad.slice(0, 3)) notice.append(el('p', item.summary, 'record-claim-text'));
    notice.append(el('span', '查看执行记录', 'record-link'));
    notice.onclick = () => {
      if (!open) toggle();
    };
  }

  function toggle() {
    open = !open;
    post('recordOpen', { open });
    if (open) post('record');
    render();
  }

  let contextKey = '';
  function update(next) {
    const nextKey = next
      ? (next.scope || '') + '/' + (next.activeConversation || '') + '/' + (next.mode || '')
      : '';
    const switched = nextKey !== contextKey;
    contextKey = nextKey;
    state = next && next.record ? next.record : undefined;
    const wasOpen = open;
    if (switched) {
      originals.clear();
      more.clear();
      expanded.clear();
    }
    if (next && next.mode === 'work') {
      if (open) {
        open = false;
        post('recordOpen', { open: false });
      }
    } else if (switched && open) post('record');
    renderNotice();
    if (open || wasOpen) render();
  }

  function receive(data) {
    originals.set(data.entryId, {
      content: typeof data.content === 'string' ? data.content : '',
      totalLines: typeof data.totalLines === 'number' ? data.totalLines : 0,
      truncated: data.truncated === true,
      error: typeof data.error === 'string' ? data.error : '',
    });
    if (open) render();
  }

  function claimSection() {
    const checks = state.claimChecks || [];
    if (!checks.length) return undefined;
    const box = el('section', undefined, 'record-claims');
    box.append(el('div', '说法核对（' + checks.length + '）', 'record-section-title'));
    for (const item of checks) {
      const row = el('p', item.summary, 'record-claim' + (item.verdict === 'mismatch' ? ' bad' : ''));
      box.append(row);
    }
    return box;
  }

  function fileSection() {
    const files = state.fileChanges || [];
    if (!files.length) return undefined;
    const box = el('section', undefined, 'record-files');
    box.append(el('div', '改动文件（' + files.length + '）', 'record-section-title'));
    for (const file of files) {
      const label = { created: '新建', modified: '修改', deleted: '删除', renamed: '重命名' }[file.action];
      const path = file.from ? file.from + ' → ' + file.path : file.path;
      const extra = file.detail || file.reason ? ' · ' + (file.detail || file.reason) : '';
      box.append(
        el(
          'p',
          label +
            ' ' +
            path +
            (file.status === 'ok' ? '' : ' · ' + (RECORD_STATUS_LABEL[file.status] || file.status)) +
            extra,
          'record-file',
        ),
      );
      const bits = [];
      if (file.before) bits.push(file.before);
      if (file.after) bits.push(file.after);
      if (file.hunks && file.hunks.length) {
        const summaries = file.hunks.map((hunk) => hunk.summary).filter(Boolean);
        bits.push(summaries.length ? '摘要：' + summaries.join('；') : '改动 ' + file.hunks.length + ' 处');
      }
      if (file.source) bits.push('来源：' + file.source);
      if (file.attribution) bits.push('归属：' + file.attribution);
      if (file.relationSource) bits.push('关系：' + file.relationSource);
      if (file.stale) bits.push('已过期' + (file.reason ? '：' + file.reason : ''));
      if (typeof file.workspaceRevision === 'number') bits.push('工作区版本 ' + file.workspaceRevision);
      if (bits.length) box.append(el('p', bits.join(' · '), 'record-file-detail'));
    }
    return box;
  }

  function stepDetail(step) {
    const box = el('div', undefined, 'record-detail');
    if (step.error) box.append(el('p', '错误：' + step.error, 'record-error'));
    if (step.input !== undefined && step.input !== null) {
      box.append(el('div', '参数', 'record-label'));
      box.append(el('pre', pretty(step.input), 'record-pre'));
    }
    const output = step.output || { text: '', totalLines: 0, truncated: false };
    const total = output.totalLines || 0;
    box.append(
      el('div', '输出 · 共 ' + total + ' 行' + (output.truncated ? '（摘要已截断）' : ''), 'record-label'),
    );
    const original = originals.get(step.entryId);
    if (original) {
      if (original.error) box.append(el('p', original.error, 'record-error'));
      else {
        const rawLines = original.content === '' ? [] : original.content.split('\n');
        const rawShown = more.get(step.entryId) || 200;
        if (!rawLines.length) box.append(el('p', '原文为空', 'record-empty'));
        else {
          box.append(el('pre', rawLines.slice(0, rawShown).join('\n'), 'record-pre record-raw'));
          if (rawLines.length > rawShown) {
            box.append(
              button('展开更多（还有 ' + (rawLines.length - rawShown) + ' 行）', () => {
                more.set(step.entryId, rawShown + 200);
                render();
              }),
            );
          }
        }
      }
      if (step.entryId) {
        box.append(button('重新读取', () => post('recordStep', { entryId: step.entryId })));
      }
      return box;
    }
    const lines = output.text === '' ? [] : output.text.split('\n');
    if (lines.length) {
      const shown = more.get(step.entryId) || 200;
      box.append(el('pre', lines.slice(0, shown).join('\n'), 'record-pre'));
      if (lines.length > shown) {
        box.append(
          button('展开更多（还有 ' + (lines.length - shown) + ' 行）', () => {
            more.set(step.entryId, shown + 200);
            render();
          }),
        );
      }
    } else {
      box.append(el('p', '没有输出', 'record-empty'));
    }
    if (step.entryId) {
      box.append(button('查看原文', () => post('recordStep', { entryId: step.entryId })));
    }
    return box;
  }

  function stepRow(step) {
    const row = el('div', undefined, 'record-step');
    const head = el('button', undefined, 'record-step-head');
    head.type = 'button';
    head.setAttribute('aria-expanded', String(expanded.has(step.index)));
    head.append(
      el('span', '#' + (step.index + 1), 'record-index'),
      el('span', RECORD_CATEGORY_LABEL[step.category] || step.category, 'record-cat'),
      el('span', step.title, 'record-title'),
    );
    if (step.target && !step.title.includes(step.target)) {
      head.append(el('span', step.target, 'record-target'));
    }
    head.append(
      el('span', RECORD_STATUS_LABEL[step.status] || step.status, 'record-status ' + step.status),
    );
    if (typeof step.durationMs === 'number')
      head.append(el('span', step.durationMs + ' ms', 'record-duration'));
    if (step.output && step.output.totalLines)
      head.append(el('span', step.output.totalLines + ' 行', 'record-lines'));
    head.onclick = () => {
      if (expanded.has(step.index)) expanded.delete(step.index);
      else expanded.add(step.index);
      render();
    };
    row.append(head);
    if (expanded.has(step.index)) row.append(stepDetail(step));
    return row;
  }

  function visibleSteps() {
    const source = view === 'key' ? state.keySteps || [] : state.steps || [];
    const needle = query.trim().toLowerCase();
    return source.filter((step) => {
      if (category !== 'all' && step.category !== category) return false;
      if (!needle) return true;
      const text = step.output && typeof step.output.text === 'string' ? step.output.text : '';
      return (step.title + ' ' + step.target + ' ' + text).toLowerCase().includes(needle);
    });
  }

  function render() {
    root.hidden = !open;
    const toggleButton = document.getElementById('record');
    if (toggleButton) toggleButton.setAttribute('aria-expanded', String(open));
    if (!open) return;
    root.textContent = '';
    if (!state) {
      root.append(el('p', '正在读取记录…', 'record-empty'));
      return;
    }
    const head = el('div', undefined, 'record-head');
    head.append(el('strong', '执行记录'));
    head.append(
      el(
        'span',
        '共 ' +
          (state.stepCount || 0) +
          ' 步' +
          (state.skippedLines ? ' · 略过 ' + state.skippedLines + ' 行' : ''),
        'record-meta',
      ),
    );
    head.append(button('刷新', () => post('record'), 'ghost'));
    head.append(button('关闭', toggle, 'ghost'));
    root.append(head);
    if (state.error) {
      root.append(el('p', state.error, 'record-error'));
      return;
    }
    if (state.loading) root.append(el('p', '正在读取记录…', 'record-empty'));
    const tabs = el('div', undefined, 'record-tabs');
    tabs.append(
      button(
        '关键步骤',
        () => {
          view = 'key';
          limit = 200;
          render();
        },
        view === 'key' ? 'positive' : '',
      ),
    );
    tabs.append(
      button(
        '全部记录',
        () => {
          view = 'all';
          limit = 200;
          render();
        },
        view === 'all' ? 'positive' : '',
      ),
    );
    const select = el('select');
    select.setAttribute('aria-label', '按类别筛选');
    for (const [value, label] of [['all', '全部类别'], ...Object.entries(RECORD_CATEGORY_LABEL)]) {
      const option = new Option(label, value);
      if (value === category) option.selected = true;
      select.append(option);
    }
    select.onchange = () => {
      category = select.value;
      limit = 200;
      render();
    };
    tabs.append(select);
    const search = el('input');
    search.type = 'search';
    search.placeholder = '搜索步骤';
    search.value = query;
    search.oninput = () => {
      query = search.value;
      searchFocus = [search.selectionStart ?? query.length, search.selectionEnd ?? query.length];
      limit = 200;
      render();
    };
    tabs.append(search);
    root.append(tabs);
    if (searchFocus) {
      search.focus();
      search.setSelectionRange(searchFocus[0], searchFocus[1]);
      searchFocus = null;
    }
    const claims = claimSection();
    if (claims) root.append(claims);
    const files = fileSection();
    if (files) root.append(files);
    const steps = visibleSteps();
    const list = el('div', undefined, 'record-steps');
    for (const step of steps.slice(0, limit)) list.append(stepRow(step));
    if (!steps.length) list.append(el('p', '没有匹配的步骤', 'record-empty'));
    root.append(list);
    if (steps.length > limit) {
      root.append(
        button('显示更多（还有 ' + (steps.length - limit) + ' 步）', () => {
          limit += 200;
          render();
        }),
      );
    }
  }

  return { toggle, update, receive };
}
