import assert from 'node:assert/strict';
import {test} from 'node:test';
import {startCloud} from './fixture.mjs';

test('public capability report accounts for formerly derived client routes', {timeout:120000},async t=>{
  const {send}=await startCloud(t,{PUBLIC_LATEST_VERSION:'2.1.0'});
  const caps=await (await send('/api/capabilities')).json();
  assert.equal(caps.schema,1);
  assert.equal(caps.installTelemetry,'product');
  assert.equal(caps.versionCheck,true);
  assert.equal(caps.legacyInstall,false);
  assert.equal(caps.managedUpdates,false);
  assert.equal(caps.mcpClientMetadata,false);
  assert.equal(caps.sessionViewer,false);
  assert.equal((await send('/api/report-install?version=1.2.3')).status,204);
  assert.deepEqual(await (await send('/api/latest-version')).json(),{version:'2.1.0'});
  for(const path of ['/api/installer/releases','/oauth/client.json','/api/unknown']) {
    assert.equal((await send(path)).status,404);
  }
  const missing=await send('/session/', {headers:{accept:'text/html'}});
  assert.equal(missing.status,404);
  assert.match(await missing.text(),/页面不存在/u);
  assert.equal((await send('/api/auth/status')).status,401);
  assert.equal((await send('/api/pm')).status,401);
  assert.equal((await send('/api/backups')).status,401);
});

test('capability contract covers paths derived by current clients',async()=>{
  const {readFile}=await import('node:fs/promises');
  const root=new URL('../../',import.meta.url);
  const derived=[
    ['crates/kiana-config/src/defaults.rs','api/report-install'],
    ['crates/kiana-core/src/changelog/version_check.rs','api/latest-version'],
    ['crates/kiana-coding-agent/src/package_manager_cli.rs','api/installer/releases'],
    ['crates/kiana-extensions/src/builtins/mcp/oauth.rs','/client.json'],
    ['crates/kiana-core/src/config.rs','KIANA_SHARE_VIEWER_URL']
  ];
  for(const [file,needle] of derived) {
    assert.ok((await readFile(new URL(file,root),'utf8')).includes(needle),file);
  }
  const routes=await readFile(new URL('cloud/src/service/capabilities.rs',root),'utf8');
  for(const key of ['legacyInstall','versionCheck','managedUpdates','mcpClientMetadata','sessionViewer']) {
    assert.ok(routes.includes('"'+key+'"'),key);
  }
});

test('operator-configured CIMD publishes only the fixed loopback callback', {timeout:120000},async t=>{
  const {send,origin}=await startCloud(t,{MCP_CIMD_LOOPBACK_PORT:'4177'});
  assert.equal((await (await send('/api/capabilities')).json()).mcpClientMetadata,true);
  for(const [path,callback] of [
    ['/oauth/client.json','/callback'],
    ['/oauth/AbcdeF012_-X/client.json','/callback/AbcdeF012_-X']
  ]) {
    const response=await send(path);
    assert.equal(response.status,200);
    const metadata=await response.json();
    assert.equal(metadata.client_id,origin+path);
    assert.deepEqual(metadata.redirect_uris,['http://127.0.0.1:4177'+callback]);
    assert.equal(metadata.token_endpoint_auth_method,'none');
  }
  assert.equal((await send('/oauth/arbitrary/metadata.json')).status,404);
});
