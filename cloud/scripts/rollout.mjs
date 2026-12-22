import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const revision = /^[a-f0-9]{40}$/;
const wrangler = new URL('../node_modules/wrangler/bin/wrangler.js', import.meta.url);
const cwd = new URL('../', import.meta.url);

export async function rollout({ stable, candidate, backup, allocate, verify, pause }) {
  if (!uuid.test(stable) || !uuid.test(candidate) || candidate === stable) throw Error('invalid version pair');
  await backup();
  try {
    for (const percent of [5, 25, 100]) {
      await allocate(stable, candidate, percent);
      await pause(percent);
      if (!await verify(percent)) throw Error('release checks failed at ' + percent + '%');
    }
  } catch (error) {
    try {
      await allocate(stable, candidate, 0);
    } catch {
      throw Error('automated rollback failed; restore stable version ' + stable + ' immediately');
    }
    throw error;
  }
}

export async function probe(origin, release, fetcher = fetch, observed = 12) {
  const checks = await Promise.all(Array.from({length: observed}, async () => {
    try {
      const res = await fetcher(new URL('/api/ready', origin), {
        cache:'no-store', redirect:'error', signal: AbortSignal.timeout(5500),
      });
      // Isolates may still be warming; every other failure fails the gate.
      if (res.status === 429) return {good:true, candidate:false};
      const data = await res.json();
      const good = res.ok && data.ok === true && data.dependencies.upstream === true;
      return {good, candidate:good && res.headers.get('x-kiana-release') === release};
    } catch {
      return {good:false, candidate:false};
    }
  }));
  return {good: checks.every(r => r.good), observed: checks.filter(r => r.candidate).length};
}

async function main(env) {
  const {KIANA_ROLLOUT_CONFIRM, KIANA_WRANGLER_CONFIG, KIANA_STABLE_VERSION,
    KIANA_CANDIDATE_VERSION, KIANA_RELEASE_REVISION, KIANA_PRODUCTION_ORIGIN,
    KIANA_ENCRYPTED_BACKUP_DIR, KIANA_RESTORE_REHEARSAL_SHA} = env;
  if (KIANA_ROLLOUT_CONFIRM !== 'apply-reviewed-rollout') throw Error('explicit rollout confirmation required');
  if (!revision.test(KIANA_RELEASE_REVISION) || KIANA_RESTORE_REHEARSAL_SHA !== KIANA_RELEASE_REVISION) {
    throw Error('current immutable revision requires a successful restore rehearsal');
  }
  const origin = new URL(KIANA_PRODUCTION_ORIGIN);
  if (origin.protocol !== 'https:' || origin.username || origin.password || origin.pathname !== '/'
      || origin.search || origin.hash) throw Error('expected production HTTPS origin');
  if (!KIANA_WRANGLER_CONFIG || !KIANA_ENCRYPTED_BACKUP_DIR) throw Error('configured Worker and encrypted storage required');
  const wr = (...args) => execFileSync(process.execPath,
    [wrangler.pathname, ...args, '--config', resolve(KIANA_WRANGLER_CONFIG)],
    {cwd, timeout: 10 * 60_000, stdio: ['ignore', 'pipe', 'pipe']}).toString();
  const activeStable = () => {
    const records = JSON.parse(wr('deployments', 'list', '--json'));
    const versions = records.at(-1)?.versions;
    return Array.isArray(versions) && versions.length === 1
      && versions[0].version_id === KIANA_STABLE_VERSION && versions[0].percentage === 100;
  };
  if (!activeStable()) throw Error('active deployment does not match stable version');
  await rollout({
    stable: KIANA_STABLE_VERSION,
    candidate: KIANA_CANDIDATE_VERSION,
    backup() {
      const folder = resolve(KIANA_ENCRYPTED_BACKUP_DIR, KIANA_RELEASE_REVISION);
      mkdirSync(folder, {mode: 0o700});
      const dump = resolve(folder, 'd1.sql');
      wr('d1', 'export', 'DB', '--remote', '--skip-confirmation', '--output', dump);
      chmodSync(dump, 0o600);
      if (!activeStable()) throw Error('active deployment changed during backup');
      wr('d1', 'migrations', 'apply', 'DB', '--remote', '--force');
    },
    allocate(stable, candidate, percent) {
      const split = percent === 0 ? [stable + '@100'] : percent === 100 ? [candidate + '@100'] :
        [stable + '@' + (100-percent), candidate + '@' + percent];
      wr('versions', 'deploy', ...split, '--yes', '--durable-objects-code-update-mode', 'deferred 30s');
    },
    pause: () => sleep(90_000),
    async verify(percent) {
      let seen = 0;
      for (let batch = 0; batch < 10; batch++) {
        const result = await probe(origin, KIANA_RELEASE_REVISION);
        if (!result.good) return false;
        seen += result.observed;
        if (seen >= (percent === 100 ? 12 : 3)) return true;
        await sleep(2_000);
      }
      return false;
    },
  });
}

if (import.meta.main) {
  process.umask(0o077);
  try {
    await main(process.env);
  } catch (error) {
    console.error(error.stderr ? 'Cloudflare operation failed; inspect the release state' : error.message);
    process.exitCode = 1;
  }
}
