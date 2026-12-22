/** @typedef {{method?:string, body?:unknown, query?:Record<string,string|number>, signal?:AbortSignal, timeout?:number, headers?:HeadersInit}} RequestOptions */

export class ConsoleError extends Error {
  /** @param {string} code @param {number} [status] */
  constructor(code, status = 0) {
    super(code);
    this.code = code;
    this.status = status;
  }
}

/** @param {string} path @param {RequestOptions} [options] */
export async function request(path, options = {}) {
  if (!path.startsWith('/api/') || /[\\\u0000-\u001f]/u.test(path)) throw new ConsoleError('invalid_path');
  const url = new URL(path, location.origin);
  if (url.origin !== location.origin || !url.pathname.startsWith('/api/')) throw new ConsoleError('invalid_path');
  for (const [key, value] of Object.entries(options.query ?? {})) url.searchParams.set(key, String(value));
  const controller = new AbortController();
  const cancel = () => controller.abort();
  if (options.signal?.aborted) cancel();
  options.signal?.addEventListener('abort', cancel, {once:true});
  let expired = false;
  const timer = setTimeout(() => { expired = true; cancel(); }, options.timeout ?? 8000);
  const headers = new Headers(options.headers);
  if (options.body !== undefined) headers.set('Content-Type', 'application/json');
  try {
    const reply = await fetch(url, {
      method: options.method ?? 'GET', headers, cache:'no-store', credentials:'same-origin',
      redirect:'error', signal:controller.signal,
      body: options.body === undefined ? undefined : JSON.stringify(options.body)
    });
    if (!reply.ok) {
      const error = await reply.json().catch(() => null);
      throw new ConsoleError(typeof error?.error === 'string' ? error.error : 'http_error', reply.status);
    }
    return reply.status === 204 ? undefined : await reply.json();
  } catch (error) {
    if (error instanceof ConsoleError) throw error;
    throw new ConsoleError(expired ? 'timeout' : navigator.onLine ? 'unavailable' : 'offline');
  } finally {
    clearTimeout(timer);
    options.signal?.removeEventListener('abort', cancel);
  }
}

/** @param {unknown} error */
export function describe(error) {
  const e = error instanceof ConsoleError ? error : new ConsoleError('unavailable');
  const status = e.status;
  if (document.documentElement.lang === 'en') {
    if (status === 401) return 'Sign in again to continue.';
    if (status === 403) return 'Your account cannot perform this action.';
    if (status === 409) return 'This page changed. Refresh and review it again.';
    if (status === 429) return 'Too many requests. Wait before trying again.';
    if (e.code === 'offline') return 'You’re offline. Reconnect and try again.';
    if (e.code === 'timeout') return 'The request timed out. Try again.';
    return 'Service unavailable. Please try again.';
  }
  if (status === 401) return '登录已过期，请重新登录。';
  if (status === 403) return '当前账号无权进行此操作。';
  if (status === 409) return '当前数据已变化，请刷新后重新核对。';
  if (status === 429) return '请求太频繁，请稍后再试。';
  if (e.code === 'offline') return '当前离线，请连接网络后重试。';
  if (e.code === 'timeout') return '连接超时，请重试。';
  return '服务暂不可用，请稍后重试。';
}

/** @param {Location|URL} [view] */
export function loginHref(view = location) {
  const params = new URLSearchParams({return: view.pathname + view.search + view.hash});
  if (view.pathname === '/pair') {
    const code = new URLSearchParams(view.search).get('user_code');
    if (code && /^KIAN-\d{6}$/u.test(code)) params.set('user_code', code);
  }
  return '/api/auth/github?' + params;
}


/** @returns {Promise<import('./console-contracts').AccountStatus>} */
export async function accountStatus() {
  const status = await request('/api/auth/status');
  if (typeof status?.accountId !== 'string' || typeof status?.expiresAt !== 'number'
      || !(status.deviceId === null || typeof status.deviceId === 'string')) {
    throw new ConsoleError('incompatible_response');
  }
  return {accountId:status.accountId,deviceId:status.deviceId,expiresAt:status.expiresAt};
}
