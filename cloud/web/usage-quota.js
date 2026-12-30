import {ConsoleError,request} from './console-api.js';
import {count, dollars, failure, time} from './console-data-page.js';

const windowLabels = {five_hour:'5 小时',weekly:'本周',monthly:'本月'};
const inputKeys = {five_hour:'fiveHour',weekly:'weekly',monthly:'monthly'};
const pageStates = new WeakMap();

function pageState(host) {
  let state = pageStates.get(host);
  if (!state) {
    state = {read:0, revision:0, accountId:null, unit:null, drafts:new Map(), draftNotice:'', render:0, saving:false, refreshAfterSave:false};
    pageStates.set(host,state);
  }
  return state;
}

function draftMessage(state,windowNames) {
  const hiddenDraft = [...state.drafts.keys()].some(name=>!windowNames.has(name));
  if (hiddenDraft) return '有尚未保存的自设上限；部分额度窗口暂不可用。';
  return state.drafts.size ? '有尚未保存的自设上限。' : '';
}

/** @param {HTMLElement} host */
export async function showQuotas(host) {
  const state = pageState(host);
  if (state.saving) {
    state.refreshAfterSave = true;
    return;
  }
  const read = ++state.read;
  const revision = state.revision;
  try {
    const data = await request('/api/usage/quota');
    if (read !== state.read || revision !== state.revision) {
      if (state.saving) state.refreshAfterSave = true;
      return;
    }
    const accountId = typeof data.accountId === 'string' ? data.accountId : null;
    if (accountId === null && data.windows.length > 0) {
      ++state.render;
      failure(host,new ConsoleError('incompatible_response'),()=>void showQuotas(host));
      return;
    }
    if (state.accountId !== null && accountId !== null && state.accountId !== accountId) {
      state.drafts.clear();
      state.draftNotice='';
      state.unit=null;
    }
    if (accountId !== null) state.accountId = accountId;
    if (data.windows.length === 0) {
      ++state.render;
      host.replaceChildren();
      return;
    }
    if (state.unit !== null && state.unit !== data.unit && state.drafts.size) {
      state.drafts.clear();
      state.draftNotice='额度单位已改变，旧单位的未保存值已清除；请按当前单位重新填写。';
    }
    state.unit=data.unit;
    draw(host,data,state);
    void pushSettings(host,state,data.accountId,state.render);
  } catch (error) {
    if (read !== state.read || revision !== state.revision) {
      if (state.saving) state.refreshAfterSave = true;
      return;
    }
    ++state.render;
    failure(host,error,()=>void showQuotas(host));
  }
}

/** @param {HTMLElement} host */
function draw(host,data,state) {
  const render = ++state.render;
  const windowNames = new Set(data.windows.map(window=>window.window));
  const title = document.createElement('h2');
  title.textContent = '额度窗口';
  const list = document.createElement('dl');
  list.className = 'console-data-summary';
  const warning = document.createElement('div');
  warning.setAttribute('role','status');
  const form = document.createElement('form');
  form.className = 'console-data-controls';
  const save = document.createElement('button');
  save.type = 'submit';
  save.textContent = '保存自设上限';
  const labels = [];
  const inputs = [];
  const number = data.unit === 'cost_micros' ? dollars : count;
  for (const window of data.windows) {
    const label = windowLabels[window.window] ?? '额度';
    const name = document.createElement('dt');
    name.textContent = label;
    const amount = document.createElement('dd');
    amount.textContent = `${number(window.used)} 已用 · ${number(window.remaining)} 剩余`;
    const reset = document.createElement('dd');
    reset.textContent = window.resetAt == null ? '下一次受理时开启' : `恢复 ${time(window.resetAt,true)}`;
    const meter = document.createElement('progress');
    meter.max = window.limit;
    meter.value = Math.min(window.limit,window.used);
    meter.setAttribute('aria-label',`${label}已用比例`);
    const card = document.createElement('div');
    card.append(name,amount,reset,meter);
    list.append(card);
    const key = `kiana.console.quota.${data.accountId}.${window.window}`;
    const threshold = window.used*10 >= window.limit*9 ? 90 : window.used*4 >= window.limit*3 ? 75 : 0;
    if (threshold && window.startAt != null && newNotice(key,window.startAt,threshold)) {
      labels.push(`${label}额度已用 ${threshold}%`);
    }
    const limitField = document.createElement('label');
    limitField.textContent = `${label}自设上限（${data.unit === 'cost_micros' ? '美元' : '请求次数'}）`;
    const limit = document.createElement('input');
    limit.type = 'number';
    const divisor = data.unit === 'cost_micros' ? 1_000_000 : 1;
    limit.min = data.unit === 'cost_micros' ? '0.000001' : '1';
    limit.step = limit.min;
    limit.max = String(window.hardLimit/divisor);
    const original = window.limit < window.hardLimit ? String(window.limit/divisor) : '';
    limit.value = state.drafts.has(window.window) ? state.drafts.get(window.window) : original;
    limit.placeholder = String(window.hardLimit/divisor);
    limit.addEventListener('input',()=>{
      if (limit.value === original) state.drafts.delete(window.window);
      else state.drafts.set(window.window,limit.value);
      state.draftNotice='';
      dirty.textContent = draftMessage(state,windowNames);
    });
    limitField.append(limit);
    form.append(limitField);
    inputs.push([inputKeys[window.window],limit,divisor,window.window]);
  }
  warning.textContent = labels.join('；');
  const dirty = document.createElement('p');
  dirty.setAttribute('role','status');
  dirty.textContent = state.draftNotice || draftMessage(state,windowNames);
  form.append(save);
  form.addEventListener('submit',async event=>{
    event.preventDefault();
    if (state.saving || state.accountId !== data.accountId || state.render !== render || state.drafts.size === 0) return;
    const submitted = inputs.filter(([, , , windowName]) => state.drafts.has(windowName));
    if (submitted.length === 0) {
      dirty.textContent='当前额度窗口不完整，暂不能保存这些改动。';
      return;
    }
    state.saving=true;
    save.disabled=true;
    for (const [,input] of inputs) input.disabled=true;
    ++state.read;
    const revision = ++state.revision;
    const accountId = data.accountId;
    try {
      const body = Object.fromEntries(submitted.map(([key,input,divisor]) => [
        key,input.value === '' ? null : Math.round(Number(input.value)*divisor)
      ]));
      const updated = await request('/api/usage/quota/soft',{
        method:'PATCH',body:{expectedAccountId:accountId,expectedUnit:data.unit,...body}
      });
      if (state.revision !== revision || state.accountId !== accountId || updated.accountId !== accountId) return;
      ++state.read;
      ++state.revision;
      for (const [, , , windowName] of submitted) state.drafts.delete(windowName);
      draw(host,updated,state);
      void pushSettings(host,state,updated.accountId,state.render);
      const confirmation = document.createElement('p');
      confirmation.setAttribute('role','status');
      confirmation.textContent='已保存自设上限。';
      host.append(confirmation);
    } catch (error) {
      if (state.revision === revision && state.accountId === accountId) {
        ++state.read;
        ++state.revision;
        failure(warning,error,()=>void showQuotas(host));
      }
    } finally {
      state.saving=false;
      if (state.accountId === accountId && state.render === render) {
        save.disabled=false;
        for (const [,input] of inputs) input.disabled=false;
      }
      if (state.refreshAfterSave) {
        state.refreshAfterSave=false;
        void showQuotas(host);
      }
    }
  });
  const note=document.createElement('p');
  note.textContent='留空沿用服务上限。各窗口恢复时间均按 UTC 显示。';
  host.replaceChildren(title,warning,list,note,dirty,form);
}

function newNotice(key,startAt,threshold) {
  try {
    const previous = JSON.parse(localStorage.getItem(key) ?? 'null');
    if (previous?.startAt === startAt && previous.threshold >= threshold) return false;
    localStorage.setItem(key,JSON.stringify({startAt,threshold}));
  } catch {
    return false;
  }
  return true;
}

/** @param {HTMLElement} host */
async function pushSettings(host,state,accountId,render) {
  try {
    const status = await request('/api/usage/quota/push');
    if (state.accountId !== accountId || state.render !== render) return;
    if (!status.configured) return;
    const options = document.createElement('p');
    const control = document.createElement('button');
    control.type = 'button';
    control.textContent = status.enabled ? '关闭浏览器额度提醒' : '开启浏览器额度提醒';
    const instructions = document.createElement('span');
    options.append(control,instructions);
    control.addEventListener('click',async()=>{
      if (state.accountId !== accountId || state.render !== render) return;
      control.disabled=true;
      try {
        const next = await request('/api/usage/quota/push',{method:'PUT',body:{enabled:!status.enabled}});
        if (state.accountId !== accountId || state.render !== render) return;
        options.remove();
        void pushSettings(host,state,accountId,render);
        const result = document.createElement('span');
        result.setAttribute('role','status');
        result.textContent = next.enabled ? '已开启额度提醒。' : '已关闭额度提醒。';
        host.append(result);
      } catch (error) {
        if (/** @type {{code?:string}} */ (error).code === 'push_subscription_required') {
          const link = document.createElement('a');
          link.href = '/pm';
          link.textContent = '先在个人管家开启浏览器通知';
          instructions.replaceChildren(document.createTextNode(' '),link);
        } else {
          failure(instructions,error,()=>control.click());
        }
      } finally {
        control.disabled=false;
      }
    });
    host.append(options);
  } catch {}
}
