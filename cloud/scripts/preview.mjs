import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync, copyFileSync } from 'node:fs';
import { resolve } from 'node:path';

const root = new URL('../../', import.meta.url);
const worker = new URL('./preview-worker.mjs', import.meta.url);
const wrangler = new URL('../node_modules/wrangler/bin/wrangler.js', import.meta.url);

const files = /^[a-zA-Z0-9][a-zA-Z0-9._/-]*\.(?:html|css|js|json|webmanifest|png|ico|svg|woff2)$/;
export function previewAsset(path, mode) {
  return mode === '100644' && path.startsWith('cloud/web/') &&
    files.test(path.slice('cloud/web/'.length))
    && path.split('/').every(part => !part.startsWith('.') && !part.startsWith('_'));
}

function stage(sha, destination) {
  if (!/^[a-f0-9]{40}$/.test(sha)) throw Error('invalid preview revision');
  mkdirSync(destination, {recursive:false});
  const git = (...args) => execFileSync('git', args,
    {cwd: root, timeout:60_000, maxBuffer:8 * 1024 * 1024});
  const entries = git('ls-tree', '-rz', sha, '--', 'cloud/web').toString().split('\0').filter(Boolean);
  for (const entry of entries) {
    const tab = entry.indexOf('\t');
    const [mode, type, blob] = entry.slice(0, tab).split(' ');
    const path = entry.slice(tab + 1);
    if (type !== 'blob' || !previewAsset(path,mode)) continue;
    const target = resolve(destination, path.slice('cloud/web/'.length));
    mkdirSync(resolve(target,'..'),{recursive:true});
    writeFileSync(target,git('cat-file','blob',blob),{flag:'wx'});
  }
  copyFileSync(worker,resolve(destination,'_worker.js'));
}
async function provider(env, operation, branch, directory) {
  const project = env.KIANA_PREVIEW_PROJECT;
  const account = env.CLOUDFLARE_ACCOUNT_ID;
  const token = env.CLOUDFLARE_API_TOKEN;
  if (!/^kiana-preview-[a-z0-9-]+$/.test(project) || !/^[a-f0-9]{32}$/.test(account) || !token) {
    throw Error('dedicated preview account/project configuration required');
  }
  const base = new URL('https://api.cloudflare.com/client/v4/accounts/' + account + '/pages/projects/' + project);
  async function api(suffix, method='GET') {
    const response = await fetch(base.href + suffix,{
      method,redirect:'error',signal:AbortSignal.timeout(15000),headers:{Authorization:'Bearer '+token},
    });
    if (!response.ok) throw Error('preview control plane HTTP ' + response.status);
    const data = await response.json();
    if (!data.success) throw Error('preview control plane operation failed');
    return data;
  }
  const metadata = (await api('')).result;
  if (metadata.production_branch === branch || metadata.name !== project) {
    throw Error('refusing to modify a production branch');
  }
  for (const configuration of Object.values(metadata.deployment_configs ?? {})) {
    const sensitive = ['env_vars','kv_namespaces','d1_databases','r2_buckets','durable_object_namespaces',
      'services','queue_producers','vectorize_bindings','ai_bindings','hyperdrive_bindings','analytics_engine_datasets'];
    if (sensitive.some(key => Object.keys(configuration[key] ?? {}).length > 0)) {
      throw Error('refusing a preview project with configured bindings');
    }
  }
  if (operation === 'publish') {
    execFileSync(process.execPath, [wrangler.pathname, 'pages', 'deploy', directory,
      '--project-name', project, '--branch', branch, '--commit-dirty=true'], {
      cwd: root, env, timeout: 120_000, stdio:['ignore','pipe','pipe'],
    });
    return;
  }
  const removals = [];
  for (let page = 1; ; page++) {
    const list = await api('/deployments?env=preview&per_page=25&page='+page);
    for (const deployment of list.result) {
      if (deployment.environment === 'preview' &&
          deployment.deployment_trigger?.metadata?.branch === branch &&
          /^[a-f0-9-]{36}$/i.test(deployment.id)) removals.push(deployment.id);
    }
    if (page >= (list.result_info?.total_pages ?? page)) break;
  }
  for (const id of removals) await api('/deployments/'+id+'?force=true','DELETE');
}

if (import.meta.main) {
  try {
    const [action, id, directory, sha] = process.argv.slice(2);
    if (action === 'stage') {
      stage(sha, directory);
    } else {
      if (!/^[1-9][0-9]{0,9}$/.test(id) || !['publish','cleanup'].includes(action)) {
        throw Error('invalid preview operation');
      }
      await provider(process.env, action, 'pr-' + id, directory);
    }
  } catch (error) {
    console.error(error.stderr ? 'preview upload failed' : error.message);
    process.exitCode = 1;
  }
}
