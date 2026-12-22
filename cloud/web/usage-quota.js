import {request} from './console-api.js';
import {count, dollars, failure, time} from './console-data-page.js';

const windowLabels = {five_hour:'5 小时',weekly:'本周',monthly:'本月'};
const inputKeys = {five_hour:'fiveHour',weekly:'weekly',monthly:'monthly'};

/** @param {HTMLElement} host */
export async function showQuotas(host) {
  try {
    const data = await request('/api/usage/quota');
    if (data.windows.length === 0) {
      host.replaceChildren();
      return;
    }
    draw(host,data);
    void pushSettings(host);
  } catch (error) {
    failure(host,error,()=>void showQuotas(host));
  }
}

/** @param {HTMLElement} host */
function draw(host,data) {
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
    limit.value = window.limit < window.hardLimit ? String(window.limit/divisor) : '';
    limit.placeholder = String(window.hardLimit/divisor);
    limitField.append(limit);
    form.append(limitField);
    inputs.push([inputKeys[window.window],limit,divisor]);
  }
  warning.textContent = labels.join('；');
  form.append(save);
  form.addEventListener('submit',async event=>{
    event.preventDefault();
    save.disabled=true;
    try {
      const body = Object.fromEntries(inputs.map(([key,input,divisor]) => [
        key,input.value === '' ? null : Math.round(Number(input.value)*divisor)
      ]));
      const updated = await request('/api/usage/quota/soft',{method:'PUT',body});
      draw(host,updated);
      void pushSettings(host);
      const confirmation = document.createElement('p');
      confirmation.setAttribute('role','status');
      confirmation.textContent='已保存自设上限。';
      host.append(confirmation);
    } catch (error) {
      failure(warning,error,()=>void showQuotas(host));
    } finally {
      save.disabled=false;
    }
  });
  const note=document.createElement('p');
  note.textContent='留空沿用服务上限。各窗口恢复时间均按 UTC 显示。';
  host.replaceChildren(title,warning,list,note,form);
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
async function pushSettings(host) {
  try {
    const status = await request('/api/usage/quota/push');
    if (!status.configured) return;
    const options = document.createElement('p');
    const control = document.createElement('button');
    control.type = 'button';
    control.textContent = status.enabled ? '关闭浏览器额度提醒' : '开启浏览器额度提醒';
    const instructions = document.createElement('span');
    options.append(control,instructions);
    control.addEventListener('click',async()=>{
      control.disabled=true;
      try {
        const next = await request('/api/usage/quota/push',{method:'PUT',body:{enabled:!status.enabled}});
        options.remove();
        void pushSettings(host);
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
