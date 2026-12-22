/** @param {HTMLElement} host @param {string} state @param {string} [message] @param {() => void} [retry] */
export function showState(host, state, message, retry) {
  const english = document.documentElement.lang === 'en';
  const labels = english ? {
    loading:'Loading…', empty:'Nothing to show yet.', error:'Service unavailable.',
    offline:'You’re offline.', expired:'Sign in again to continue.'
  } : {
    loading:'正在加载…', empty:'暂时没有数据。', error:'服务暂不可用。',
    offline:'当前离线。', expired:'登录已过期，请重新登录。'
  };
  const text = document.createElement('p');
  text.textContent = message ?? labels[/** @type {keyof typeof labels} */ (state)] ?? '';
  host.dataset.state = state;
  host.setAttribute('aria-busy', String(state === 'loading'));
  host.replaceChildren(text);
  if (retry) {
    const button = document.createElement('button');
    button.type = 'button';
    button.textContent = english ? 'Retry' : '重试';
    button.addEventListener('click', retry);
    host.append(button);
  }
}

/** @param {string} caption @param {string[]} columns @param {(string|Node)[][]} rows */
export function dataTable(caption, columns, rows) {
  const scroller = document.createElement('div');
  scroller.className = 'console-table';
  scroller.tabIndex = 0;
  scroller.setAttribute('role', 'region');
  scroller.setAttribute('aria-label', caption);
  const table = document.createElement('table');
  table.createCaption().textContent = caption;
  const headers = table.createTHead().insertRow();
  for (const column of columns) {
    const cell = document.createElement('th');
    cell.scope = 'col';
    cell.textContent = column;
    headers.append(cell);
  }
  const body = table.createTBody();
  for (const row of rows) {
    const target = body.insertRow();
    for (const value of row) target.insertCell().append(value);
  }
  scroller.append(table);
  return scroller;
}

/** @param {string} from @param {string} to @param {(from:string,to:string)=>void} onChange */
export function dateRange(from, to, onChange) {
  const group = document.createElement('fieldset');
  const english = document.documentElement.lang === 'en';
  const make = (name, value) => {
    const label = document.createElement('label');
    label.textContent = name;
    const input = document.createElement('input');
    input.type = 'date';
    input.value = value;
    label.append(input);
    group.append(label);
    return input;
  };
  const start = make(english ? 'From' : '起始日期', from);
  const end = make(english ? 'To' : '结束日期', to);
  group.addEventListener('change', () => {
    if (start.value && end.value && start.value <= end.value) onChange(start.value, end.value);
  });
  return group;
}

/** @param {{title:string,message:string,confirmLabel:string}} options */
export function confirmAction({title, message, confirmLabel}) {
  const previous = /** @type {HTMLElement|null} */ (document.activeElement);
  const dialog = document.createElement('dialog');
  const form = document.createElement('form');
  form.method = 'dialog';
  const heading = document.createElement('h2');
  heading.id = 'console-confirm-title';
  heading.textContent = title;
  dialog.setAttribute('aria-labelledby', heading.id);
  const summary = document.createElement('p');
  summary.textContent = message;
  const cancel = document.createElement('button');
  cancel.value = 'cancel';
  cancel.textContent = document.documentElement.lang === 'en' ? 'Cancel' : '取消';
  const confirm = document.createElement('button');
  confirm.value = 'confirm';
  confirm.textContent = confirmLabel;
  form.append(heading, summary, cancel, confirm);
  dialog.append(form);
  document.body.append(dialog);
  dialog.showModal();
  cancel.focus();
  return new Promise(resolve => {
    dialog.addEventListener('close', () => {
      const accepted = dialog.returnValue === 'confirm';
      dialog.remove();
      previous?.focus();
      resolve(accepted);
    }, {once:true});
  });
}

/** @param {string} label @param {{label:string,value:number}[]} points */
export function barChart(label, points) {
  const list = document.createElement('ul');
  list.setAttribute('aria-label', label);
  const max = Math.max(1, ...points.map(point => point.value));
  for (const point of points) {
    const li = document.createElement('li');
    const bar = document.createElement('progress');
    bar.max = max;
    bar.value = point.value;
    bar.setAttribute('aria-label', point.label);
    li.append(point.label + ' · ' + new Intl.NumberFormat().format(point.value), bar);
    list.append(li);
  }
  return list;
}
