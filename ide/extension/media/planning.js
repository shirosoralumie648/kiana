'use strict';

const renderPlanning = (() => {
  let controlsKey = '';
  let dialogScope = '';
  const dialogCards = new Map();
  let editorKey = '';
  let comments = [];

  function node(tag, text) {
    const element = document.createElement(tag);
    if (text) element.textContent = text;
    return element;
  }

  function button(label, callback, disabled = false) {
    const element = node('button', label);
    element.type = 'button';
    element.disabled = disabled;
    element.onclick = callback;
    return element;
  }

  function questionCard(dialog, post) {
    const card = node('form');
    card.append(node('h3', 'Agent 需要你的回答'));
    const answers = dialog.request.questions.map((question, position) => {
      const group = node('fieldset');
      group.append(node('legend', question.question));
      const choices = question.options.map((option) => {
        const label = node('label');
        const input = node('input');
        input.type = question.multiSelect ? 'checkbox' : 'radio';
        input.name = 'question-' + position;
        label.append(input, node('span', option.label));
        if (option.description) label.append(node('small', option.description));
        group.append(label);
        return input;
      });
      const label = node('label', '自定义回答');
      const other = node('input');
      other.type = 'text';
      other.maxLength = 2000;
      label.append(other);
      group.append(label);
      if (!question.multiSelect) {
        other.oninput = () => {
          if (other.value.trim())
            choices.forEach((choice) => {
              choice.checked = false;
            });
        };
        choices.forEach((choice) => {
          choice.onchange = () => {
            other.value = '';
          };
        });
      }
      card.append(group);
      return () => ({
        selectedIndices: choices.flatMap((choice, index) => (choice.checked ? [index] : [])),
        other: other.value.trim() || null,
      });
    });
    const status = node('p');
    status.setAttribute('role', 'status');
    const submit = node('button', '提交回答');
    submit.type = 'submit';
    card.append(
      status,
      submit,
      button('跳过提问', () => post('planningReply', { id: dialog.request_id, cancelled: true })),
    );
    card.onsubmit = (event) => {
      event.preventDefault();
      const values = answers.map((answer) => answer());
      if (values.some((answer) => !answer.selectedIndices.length && !answer.other)) {
        status.textContent = '每道题至少填写一个答案。';
        return;
      }
      post('planningReply', { id: dialog.request_id, answers: values });
    };
    return card;
  }

  function planCard(dialog, post) {
    const card = node('section');
    card.append(node('h3', '计划等待批准'));
    const label = node('label', '修改意见');
    const feedback = node('textarea');
    feedback.rows = 2;
    feedback.maxLength = 2000;
    label.append(feedback);
    card.append(
      label,
      button('批准并开始', () => post('planningReply', { id: dialog.request_id, choice: 'accept_manual' })),
      button('继续修改', () => {
        const text = [...comments, feedback.value.trim()].filter(Boolean).join('\n');
        post('planningReply', { id: dialog.request_id, choice: 'keep_planning', feedback: text });
      }),
    );
    return card;
  }

  function planControls(plan, state, post, root) {
    const key = JSON.stringify([
      state.scope,
      plan.mode,
      plan.permission,
      plan.revision,
      plan.document,
      Boolean(state.busy),
    ]);
    if (key === controlsKey) return;
    controlsKey = key;
    root.replaceChildren();
    const mode = (action, details = {}) => post('planningMode', { value: action, ...details });
    const permission =
      {
        'read-only': '只读，禁止改文件',
        default: '写文件需审批',
        workspace: '允许在工作区写文件',
        'accept-edits': '允许在工作区写文件',
        bypass: '允许写文件 · 跳过权限检查',
      }[plan.permission] || '按 Host 规则决定是否可写';
    root.append(
      node(
        'p',
        plan.mode === 'plan'
          ? '计划模式 · 只读，批准后按原权限执行'
          : plan.mode === 'ask_only'
            ? '只问不改 · 只读'
            : '执行模式 · ' + permission,
      ),
    );
    if (plan.mode === 'plan') {
      if (plan.can_leave_plan) root.append(button('退出计划模式', () => mode('leave'), state.busy));
      const documentKey = state.scope + '/' + plan.revision;
      if (editorKey !== documentKey) {
        editorKey = documentKey;
        comments = [];
      }
      const details = node('details');
      details.append(node('summary', '计划文档'));
      const editor = node('textarea');
      editor.rows = 8;
      editor.maxLength = 32768;
      editor.value = plan.document?.text || '';
      editor.readOnly = state.busy || plan.document?.editable === false;
      editor.setAttribute('aria-label', '计划 Markdown');
      details.append(editor);
      if (!editor.readOnly)
        details.append(
          button('保存计划', () => mode('save', { content: editor.value, revision: plan.revision })),
        );
      const addComment = button('为当前行留意见', () => {
        const line = editor.value.slice(0, editor.selectionStart).split('\n').length;
        commentLabel.textContent = '第 ' + line + ' 行的意见';
        comment.hidden = false;
        commentLine = line;
        commentInput.focus();
      });
      const comment = node('div');
      comment.hidden = true;
      const commentLabel = node('span');
      const commentInput = node('input');
      commentInput.setAttribute('aria-label', '行意见');
      commentInput.maxLength = 240;
      let commentLine = 1;
      const status = node('p', comments.join('\n'));
      status.setAttribute('role', 'status');
      comment.append(
        commentLabel,
        commentInput,
        button('保留意见', () => {
          if (!commentInput.value.trim() || comments.length >= 6) return;
          comments.push('第 ' + commentLine + ' 行：' + commentInput.value.trim());
          status.textContent = comments.join('\n');
          commentInput.value = '';
          comment.hidden = true;
          addComment.focus();
        }),
      );
      details.append(addComment, comment, status);
      root.append(details);
    } else if (plan.mode === 'ask_only') {
      root.append(button('退出只问不改', () => mode('end_ask_only'), state.busy));
    } else {
      if (plan.available) root.append(button('进入计划模式', () => mode('enter'), state.busy));
      if (plan.can_start_ask_only) root.append(button('只问不改', () => mode('ask_only'), state.busy));
    }
  }

  return function render(state, post) {
    const root = document.getElementById('planning');
    const todo = document.getElementById('todo');
    const dialogs = document.getElementById('planning-dialogs');
    const plan = state.ready && state.mode === 'agent' && state.planning;
    root.hidden = !plan;
    todo.hidden = !plan || !plan.steps?.length;
    dialogs.hidden = !plan || !state.dialogs?.length;
    if (!plan) return;
    planControls(plan, state, post, root);
    const listKey = JSON.stringify(plan.steps);
    if (listKey !== todo.dataset.steps) {
      todo.dataset.steps = listKey;
      const list = node('ul');
      for (const step of plan.steps ?? []) {
        const stateLabel =
          { completed: '✓ 已完成', in_progress: '● 进行中', blocked: '！受阻' }[step.status] || '○ 待处理';
        list.append(node('li', stateLabel + ' · ' + step.text));
      }
      todo.replaceChildren(node('h2', '待办'), list);
    }
    if (dialogScope !== state.scope) {
      dialogScope = state.scope;
      dialogCards.clear();
      dialogs.replaceChildren();
    }
    const active = new Set();
    for (const [index, dialog] of (state.dialogs || []).entries()) {
      const signature = JSON.stringify(dialog);
      let entry = dialogCards.get(dialog.request_id);
      if (!entry || entry.signature !== signature) {
        entry?.element.remove();
        const element = dialog.method === 'ask_user' ? questionCard(dialog, post) : planCard(dialog, post);
        entry = { signature, element };
        dialogCards.set(dialog.request_id, entry);
      }
      active.add(dialog.request_id);
      if (dialogs.children[index] !== entry.element) {
        dialogs.insertBefore(entry.element, dialogs.children[index] || null);
      }
    }
    for (const [id, entry] of dialogCards) {
      if (!active.has(id)) {
        entry.element.remove();
        dialogCards.delete(id);
      }
    }
  };
})();
