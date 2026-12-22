import {describe, loginHref} from './console-api.js';
import {showState} from './console-components.js';

/** @param {HTMLElement} host @param {unknown} error @param {() => void} retry */
export function failure(host, error, retry) {
  const status = /** @type {{status?:number,code?:string}|null} */ (error);
  if (status?.status === 401) {
    showState(host, 'expired', describe(error));
    const link = document.createElement('a');
    link.href = loginHref();
    link.textContent = document.documentElement.lang === 'en' ? 'Sign in again' : '重新登录';
    host.append(link);
  } else {
    showState(host, status?.code === 'offline' ? 'offline' : 'error', describe(error), retry);
  }
}

/** @param {number|null|undefined} value @param {boolean} [utc] */
export function time(value, utc = false) {
  return value == null ? '—' : new Intl.DateTimeFormat(document.documentElement.lang, {
    dateStyle:'medium', timeStyle:'short', ...(utc ? {timeZone:'UTC'} : {})
  }).format(value) + (utc ? ' UTC' : '');
}

/** @param {number|null|undefined} value */
export function count(value) {
  return value == null ? '—' : new Intl.NumberFormat(document.documentElement.lang).format(value);
}

/** @param {number|null|undefined} value */
export function dollars(value) {
  return value == null ? (document.documentElement.lang === 'en' ? 'Unknown' : '未知') : new Intl.NumberFormat(document.documentElement.lang, {
    style:'currency', currency:'USD', maximumFractionDigits:6
  }).format(value / 1_000_000);
}

/** @param {HTMLElement} host @param {string} label @param {{label:string,value:string}[]} values */
export function summary(host, label, values) {
  const list = document.createElement('dl');
  list.className = 'console-data-summary';
  list.setAttribute('aria-label', label);
  for (const item of values) {
    const entry = document.createElement('div');
    const name = document.createElement('dt');
    const value = document.createElement('dd');
    name.textContent = item.label;
    value.textContent = item.value;
    entry.append(name, value);
    list.append(entry);
  }
  host.replaceChildren(list);
}
