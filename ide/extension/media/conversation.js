/* global document, navigator */
'use strict';

// Render a bounded math subset using inert MathML text nodes.
function conversationMath(value) {
  const math = document.createElementNS('http://www.w3.org/1998/Math/MathML', 'math');
  math.classList.add('message-math');
  math.setAttribute('aria-label', '公式 ' + value);
  const atom = (kind, text) => {
    const item = document.createElementNS(math.namespaceURI, kind);
    item.textContent = text;
    return item;
  };
  const sequence = document.createElementNS(math.namespaceURI, 'mrow');
  const greek = { alpha: 'α', beta: 'β', gamma: 'γ', pi: 'π', theta: 'θ', sum: '∑' };
  for (const match of value.matchAll(
    /\\(frac)\{([^{}]{1,96})\}\{([^{}]{1,96})\}|\\(alpha|beta|gamma|pi|theta|sum)|([0-9]+)|([A-Za-z])|([^\s])/gu,
  )) {
    if (match[1]) {
      const fraction = document.createElementNS(math.namespaceURI, 'mfrac');
      fraction.append(atom('mtext', match[2]), atom('mtext', match[3]));
      sequence.append(fraction);
    } else if (match[4]) sequence.append(atom('mi', greek[match[4]]));
    else if (match[5]) sequence.append(atom('mn', match[5]));
    else if (match[6]) sequence.append(atom('mi', match[6]));
    else sequence.append(atom('mo', match[7]));
  }
  math.append(sequence);
  return math;
}

const bareFileExtensions = new Set([
  'c',
  'cfg',
  'conf',
  'cpp',
  'cs',
  'css',
  'csv',
  'go',
  'h',
  'hpp',
  'html',
  'java',
  'js',
  'json',
  'jsx',
  'kt',
  'lock',
  'md',
  'mdx',
  'mjs',
  'py',
  'rb',
  'rs',
  'scss',
  'sh',
  'sql',
  'swift',
  'toml',
  'ts',
  'tsx',
  'txt',
  'vue',
  'xml',
  'yaml',
  'yml',
]);

function conversationMarkdown(root, text, navigate, codeAction) {
  const element = (tag, value) => {
    const node = document.createElement(tag);
    if (value !== undefined) node.textContent = value;
    return node;
  };
  const safeFile = (value) => {
    if (
      /^[A-Za-z]:/u.test(value) ||
      /^[A-Za-z][A-Za-z0-9+.-]*:\/\//u.test(value) ||
      /[\u0000-\u001f\\]/u.test(value)
    )
      return false;
    const hasLine = /:[1-9]\d{0,6}$/u.test(value);
    const path = value.replace(/:[1-9]\d{0,6}$/u, '');
    const extension = /\.([A-Za-z0-9]+)$/u.exec(path)?.[1]?.toLowerCase();
    return (
      (hasLine || path.includes('/') || bareFileExtensions.has(extension ?? '')) &&
      path.length > 0 &&
      !path.startsWith('/') &&
      !path.split('/').some((part) => part === '..' || part === '') &&
      /(?:^|\/)[^/:]+\.[A-Za-z0-9]+$/u.test(path)
    );
  };
  const inline = (parent, line) => {
    let cursor = 0;
    for (const token of line.matchAll(
      /`([^`]+)`|\*\*([^*]+)\*\*|\$([^$]+)\$|\[([^\]]+)\]\(([^\s)]+)\)/gu,
    )) {
      parent.append(line.slice(cursor, token.index));
      const candidate = token[1] ?? token[5];
      if (candidate && safeFile(candidate)) {
        const link = element('button', token[4] ?? candidate);
        link.type = 'button';
        link.className = 'message-file';
        link.onclick = () => navigate(candidate);
        parent.append(link);
      } else if (token[1] && /^[A-Za-z_][A-Za-z0-9_]*\(\)$/u.test(token[1])) {
        const symbol = element('button', token[1]);
        symbol.type = 'button';
        symbol.className = 'message-file';
        symbol.onclick = () => codeAction('symbol', token[1].slice(0, -2));
        parent.append(symbol);
      } else if (token[1]) {
        parent.append(element('code', token[1]));
      } else if (token[2]) {
        parent.append(element('strong', token[2]));
      } else if (token[3]) {
        parent.append(token[3].length <= 1024 ? conversationMath(token[3]) : token[0]);
      } else {
        parent.append(token[0]);
      }
      cursor = token.index + token[0].length;
    }
    parent.append(line.slice(cursor));
  };
  const lines = text.split('\n');
  for (let i = 0; i < lines.length; ) {
    const line = lines[i++];
    const fence = /^\s{0,3}```([a-z\d_-]*)\s*$/iu.exec(line);
    if (fence) {
      const body = [];
      while (i < lines.length && !/^\s{0,3}```\s*$/u.test(lines[i])) body.push(lines[i++]);
      if (i < lines.length) i++;
      const value = body.join('\n');
      const box = element('figure');
      const caption = element('figcaption', fence[1] || '代码');
      for (const [title, action] of [
        ['复制', 'copy'],
        ['插入', 'insert'],
        ['预览应用', 'patch'],
      ]) {
        const button = element('button', title);
        button.type = 'button';
        button.onclick = () => codeAction(action, value);
        caption.append(button);
      }
      const pre = element('pre');
      const code = element('code');
      if (fence[1] && value.length < 12000) {
        let cursor = 0;
        for (const token of value.matchAll(
          /\b(?:fn|pub|const|let|if|else|class|function|return|async|await|def|import|while|for|match|use|struct|impl)\b|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|\/\/[^\n]*/gu,
        )) {
          code.append(value.slice(cursor, token.index));
          const span = element('span', token[0]);
          span.className = 'message-syntax';
          code.append(span);
          cursor = token.index + token[0].length;
        }
        code.append(value.slice(cursor));
      } else code.textContent = value;
      pre.append(code);
      box.append(caption, pre);
      root.append(box);
    } else if (/^#{1,6}\s/u.test(line)) {
      const [, marks, value] = /^(#{1,6})\s+(.*)$/u.exec(line);
      const heading = element('h' + Math.min(6, marks.length + 1));
      inline(heading, value);
      root.append(heading);
    } else if (/^\s*([-+*]|\d+[.)])\s+/u.test(line)) {
      const ordered = /^\s*\d/u.test(line);
      const rule = ordered ? /^\s*\d+[.)]\s+(.*)$/u : /^\s*[-+*]\s+(.*)$/u;
      const list = element(ordered ? 'ol' : 'ul');
      let item = line;
      for (;;) {
        const li = element('li');
        inline(li, rule.exec(item)[1]);
        list.append(li);
        if (i >= lines.length || !rule.test(lines[i])) break;
        item = lines[i++];
      }
      root.append(list);
    } else if (line.includes('|') && /^\s*\|?\s*:?-+/u.test(lines[i] ?? '') && lines[i].includes('|')) {
      const table = element('table');
      const header = table.createTHead().insertRow();
      const cells = (value) =>
        value
          .trim()
          .replace(/^\||\|$/gu, '')
          .split('|');
      for (const cell of cells(line)) {
        const th = element('th');
        th.scope = 'col';
        inline(th, cell.trim());
        header.append(th);
      }
      i++;
      const body = table.createTBody();
      while (i < lines.length && lines[i].includes('|')) {
        const row = body.insertRow();
        for (const cell of cells(lines[i++])) inline(row.insertCell(), cell.trim());
      }
      root.append(table);
    } else if (line) {
      const paragraph = element('p');
      inline(paragraph, line);
      root.append(paragraph);
    }
  }
}

function toolSummaryTitle(row) {
  const text = typeof row.text === 'string' ? row.text : '';
  const denied =
    row.failed === true &&
    (text.includes('Permission denied') ||
      text.includes('权限策略不允许') ||
      text.includes('当前权限策略不允许') ||
      text.includes('policy denied'));
  const label = row.failed ? (denied ? '已拒绝（策略或权限未放行）' : '执行失败') : '执行步骤';
  return label + ' · ' + (row.purpose || '工具');
}

function conversationView(host, post) {
  const entries = new Map();
  const message = (row) => {
    const article = document.createElement('article');
    article.className = row.role;
    if (row.id) article.id = 'message-' + row.id;
    const action = (kind, value) => post('conversationAction', { kind, value, id: row.id });
    if (row.role === 'tool') {
      const details = document.createElement('details');
      details.open = row.failed === true;
      const title = document.createElement('summary');
      title.textContent = toolSummaryTitle(row);
      const output = document.createElement('pre');
      output.textContent = row.text;
      details.append(title, output);
      article.append(details);
    } else if (row.role === 'assistant') {
      conversationMarkdown(article, row.text, (path) => action('open', path), action);
      if (typeof row.errorText === 'string' && row.errorText) {
        const note = document.createElement('div');
        note.className = 'message-error-text';
        note.textContent = row.errorText;
        article.append(note);
      }
      if (typeof row.errorDetail === 'string' && row.errorDetail) {
        const detail = document.createElement('details');
        detail.className = 'message-error-detail';
        const summary = document.createElement('summary');
        summary.textContent = '错误详情';
        const body = document.createElement('pre');
        body.textContent = row.errorDetail;
        detail.append(summary, body);
        article.append(detail);
      }
      const toolbar = document.createElement('div');
      toolbar.className = 'message-actions';
      for (const [title, kind] of [
        ['复制回复', 'copy'],
        ['有用', 'like'],
        ['没用', 'dislike'],
        ['重新生成', 'retry'],
      ]) {
        const button = document.createElement('button');
        button.type = 'button';
        button.textContent = title;
        if (kind === 'retry' && !row.id) continue;
        button.onclick = () => action(kind, kind === 'copy' ? row.text : undefined);
        toolbar.append(button);
      }
      if (row.id) {
        const fork = document.createElement('button');
        fork.type = 'button';
        fork.textContent = '从这里分支';
        fork.onclick = () => post('forkConversation', { entry: row.id });
        toolbar.append(fork);
      }
      const usage = row.usage;
      if (usage) {
        const detail = document.createElement('small');
        detail.textContent = [
          Number.isFinite(usage.elapsed) && usage.elapsed + ' ms',
          Number.isFinite(usage.input) && usage.input + ' 输入 token',
          Number.isFinite(usage.output) && usage.output + ' 输出 token',
          Number.isFinite(usage.cost) && '$' + usage.cost,
          Number.isFinite(usage.context) && usage.context + ' 上下文 token',
        ]
          .filter(Boolean)
          .join(' · ');
        if (detail.textContent) toolbar.append(detail);
      }
      article.append(toolbar);
    } else {
      const body = document.createElement('span');
      body.className = 'user-message';
      body.textContent = row.text;
      article.append(body);
      if (row.role === 'user' && row.id) {
        const button = document.createElement('button');
        button.type = 'button';
        button.textContent = '回到这里';
        button.onclick = () => post('returnToCheckpoint', { entry: row.id });
        const fork = document.createElement('span');
        fork.className = 'message-action';
        fork.setAttribute('role', 'button');
        fork.tabIndex = 0;
        fork.textContent = '从这里分支';
        const branch = () => post('forkConversation', { entry: row.id });
        fork.onclick = branch;
        fork.onkeydown = (event) => {
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault();
            branch();
          }
        };
        article.append(button, fork);
      }
    }
    if (Array.isArray(row.images) && row.images.length > 0) {
      const box = document.createElement('div');
      box.className = 'message-images';
      const count = document.createElement('div');
      count.className = 'message-images-count';
      count.textContent = '图片 ' + row.images.length + ' 张';
      box.append(count);
      for (const img of row.images) {
        const okThumb =
          !!img &&
          typeof img.dataUrl === 'string' &&
          /^data:image\/(png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/.test(img.dataUrl);
        if (okThumb) {
          const imgEl = document.createElement('img');
          imgEl.className = 'message-image-thumb';
          imgEl.src = img.dataUrl;
          imgEl.alt = '图片缩略图';
          box.append(imgEl);
        }
        const note =
          img && typeof img.note === 'string' && img.note ? img.note : okThumb ? '' : '图片预览加载中…';
        if (note) {
          const n = document.createElement('div');
          n.className = 'message-image-note';
          n.textContent = note;
          box.append(n);
        }
      }
      article.append(box);
    }
    if (typeof row.imageNotice === 'string' && row.imageNotice) {
      const notice = document.createElement('div');
      notice.className = 'message-image-notice';
      notice.textContent = row.imageNotice;
      article.append(notice);
    }
    if (row.canSwitchVision === true && row.imageNotice) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'message-vision-switch';
      button.textContent = '换一个能看图的模型';
      button.onclick = () => {
        post('switchVisionModel', {});
      };
      article.append(button);
    }
    return article;
  };
  return (rows, scope) => {
    const seen = new Set();
    let before = host.firstChild;
    rows.forEach((row, index) => {
      const key = scope + '/' + (row.id ?? index);
      const signature = JSON.stringify(row);
      seen.add(key);
      let cached = entries.get(key);
      if (cached?.signature !== signature) {
        const node = message(row);
        cached?.node.remove();
        cached = { node, signature };
        entries.set(key, cached);
      }
      if (before !== cached.node)
        host.insertBefore(cached.node, before && before.parentNode === host ? before : null);
      before = cached.node.nextSibling;
    });
    for (const [key, cached] of entries) {
      if (seen.has(key)) continue;
      cached.node.remove();
      entries.delete(key);
    }
  };
}
