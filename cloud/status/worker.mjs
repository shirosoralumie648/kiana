// Separately deployed observer. Its storage never contains application data.
const components = ['gateway', 'assistant', 'relay', 'backups'];
const states = new Set(['operational', 'degraded', 'unavailable', 'unknown']);
const keys = ['d1', 'catalog', 'backups', 'relay', 'upstream'];

function unknown() {
  return Object.fromEntries(components.map(name => [name, 'unknown']));
}

function checks(report) {
  return Object.fromEntries(keys.map(key => [key,
    report?.dependencies?.[key] === true ? 'operational' :
      report?.dependencies?.[key] === false ? 'unavailable' : 'unknown',
  ]));
}

export function classify(report) {
  const d = report?.dependencies;
  if (!d || keys.some(key => typeof d[key] !== 'boolean' && !(key === 'upstream' && d[key] === null))) {
    return unknown();
  }
  return {
    gateway: !d.d1 || d.upstream === false ? 'unavailable' :
      !d.catalog ? 'degraded' : d.upstream === null ? 'unknown' : 'operational',
    assistant: d.d1 && d.relay ? 'operational' : 'unavailable',
    relay: d.d1 && d.relay ? 'operational' : 'unavailable',
    backups: d.d1 && d.backups ? 'operational' : 'unavailable',
  };
}

export function update(history, current, checkedAt) {
  const incidents = history.filter(row => Number.isSafeInteger(row.at)
    && components.includes(row.component) && states.has(row.state))
    .filter(row => row.at >= checkedAt - 30 * 86400_000);
  for (const component of components) {
    const latest = incidents.find(row => row.component === component);
    if (latest?.state !== current[component]) {
      incidents.unshift({at: checkedAt, component, state: current[component]});
    }
  }
  return {checkedAt, current, history: incidents.slice(0, 120)};
}

export async function sample(env, fetcher = fetch, at = Date.now()) {
  let current = unknown();
  let dependencies = checks(null);
  try {
    const origin = new URL(env.SERVICE_ORIGIN);
    if (origin.protocol !== 'https:' || origin.username || origin.password || origin.pathname !== '/'
        || origin.search || origin.hash) throw Error('invalid origin');
    const reply = await fetcher(new URL('/api/ready', origin), {
      redirect: 'error', signal: AbortSignal.timeout(4500),
    });
    if ([200, 503].includes(reply.status)) {
      const report = await reply.json();
      current = classify(report);
      dependencies = checks(report);
    }
  } catch {
    // The main site may be down. The status site stays available.
  }
  const last = await env.STATUS.get('latest', 'json');
  const next = {...update(last?.history ?? [], current, at), dependencies};
  await env.STATUS.put('latest', JSON.stringify(next));
  return next;
}

export default {
  async scheduled(_event, env) {
    await sample(env);
  },
  async fetch(req, env) {
    const path = new URL(req.url).pathname;
    if (req.method === 'GET' && path === '/summary.json') {
      const result = await env.STATUS.get('latest', 'json');
      const stale = !result || Date.now() - result.checkedAt > 20 * 60_000;
      return Response.json(stale ? {
        checkedAt: result?.checkedAt ?? null, current: unknown(), dependencies: checks(null),
        history: result?.history ?? [],
      } : result, {headers: {'Cache-Control': 'no-store'}});
    }
    return env.ASSETS.fetch(req);
  },
};
