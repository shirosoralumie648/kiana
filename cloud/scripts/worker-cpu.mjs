// Cloudflare reports CPU quantiles in microseconds. Do not use wall time,
// or infer the Workers plan from an absent per-version limit.
const WINDOW_MINUTES = 15;
const FREE_REFERENCE_MS = 10;
const WARN_AT = 0.8;
const query = `query WorkerCpu($account: string!, $script: string!, $start: Time!, $end: Time!) {
  viewer {
    accounts(filter: { accountTag: $account }) {
      workersInvocationsAdaptive(
        limit: 1
        filter: { scriptName: $script, datetime_geq: $start, datetime_leq: $end }
      ) {
        sum { requests }
        quantiles { cpuTimeP99 }
      }
    }
  }
}`;

const unavailable = '· Worker CPU 未测，无法读取分析数据，请稍后重试。';
const permission = '· Worker CPU 未测，请核对 Cloudflare 账号的 Account Analytics 读取权限。';
const empty = `· Worker CPU 未测，最近 ${WINDOW_MINUTES} 分钟没有可用的请求样本。`;

// Shift the decimal point in the reported value. Dividing in binary can
// display 39999.9 µs as 39.999900000000004 ms. Rounding can hide a boundary.
function milliseconds(us) {
  const [value, exponent] = String(us).split('e');
  if (exponent !== undefined) return `${value}e${Number(exponent) - 3}`;
  const [whole, fraction = ''] = value.split('.');
  const digits = whole.padStart(4, '0');
  return `${digits.slice(0, -3)}.${digits.slice(-3)}${fraction}`;
}

function summarize(rows, limitMs) {
  if (!Array.isArray(rows) || rows.length > 1) return unavailable;
  if (!rows.length || rows[0]?.sum?.requests === 0) return empty;
  const requests = rows[0]?.sum?.requests;
  const us = rows[0]?.quantiles?.cpuTimeP99;
  if (!Number.isSafeInteger(requests) || requests < 0 || !Number.isFinite(us) || us < 0) return unavailable;

  const configured = Number.isFinite(limitMs) && limitMs > 0;
  const ms = configured ? limitMs : FREE_REFERENCE_MS;
  const basis = configured ? 'Worker 配置上限' : '免费版参考值（未读到当前上限）';
  const p99 = milliseconds(us);
  const summary = `Worker CPU 最近 ${WINDOW_MINUTES} 分钟 ${requests} 次请求，P99 ${p99} ms，${basis} ${ms} ms`;
  if (us >= ms * 1000) return '⚠ ' + summary + '，已达到或超过该值，请核对超限错误。';
  if (us >= ms * 1000 * WARN_AT) return '⚠ ' + summary + '，已达到该值的 80%，请关注 CPU 用量。';
  return '· ' + summary + '。';
}

export async function workerCpuReport({ request, id, token, name, limitMs, now = Date.now() }) {
  try {
    const response = await request('https://api.cloudflare.com/client/v4/graphql', {
      method: 'POST',
      redirect: 'error',
      signal: AbortSignal.timeout(12000),
      headers: { authorization: 'Bearer ' + token, 'content-type': 'application/json' },
      body: JSON.stringify({
        query,
        variables: {
          account: id,
          script: name,
          start: new Date(now - WINDOW_MINUTES * 60000).toISOString(),
          end: new Date(now).toISOString(),
        },
      }),
    });
    if (response.status === 401 || response.status === 403) return permission;
    if (!response.ok) return unavailable;
    const result = await response.json();
    if (result?.errors != null && !Array.isArray(result.errors)) return unavailable;
    if (result?.errors?.length) {
      return result.errors.some(({ message }) =>
        /permission|forbidden|not authori[sz]ed|access denied|does not have access|not permitted|not allowed/i.test(
          message,
        ),
      )
        ? permission
        : unavailable;
    }
    const accounts = result?.data?.viewer?.accounts;
    if (!Array.isArray(accounts) || accounts.length !== 1) return unavailable;
    return summarize(accounts[0]?.workersInvocationsAdaptive, limitMs);
  } catch {
    // Never print HTTP bodies, response headers or errors from the transport.
    return unavailable;
  }
}
