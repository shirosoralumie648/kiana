import { test } from 'node:test';
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { startCloud, waitFor } from './fixture.mjs';
import { terminal } from './terminal.mjs';

test('two independent CLI homes log in, connect, read and revoke',
    {skip:!process.env.KIANA_TEST_BIN,timeout:180000},async t=>{
  const cloud=await startCloud(t);
  const owner=await cloud.browser();
  const first=terminal(t,cloud.origin,'Laptop');
  const second=terminal(t,cloud.origin,'Builder');
  const a=await first.login(cloud,owner);
  const b=await second.login(cloud,owner);
  assert.notEqual(a.id,b.id);
  assert.equal(a.account,b.account);
  const plan=JSON.parse(await first.call(['connect','--dry-run','--json']));
  assert.equal(plan.endpoint,cloud.origin.replace('http:','ws:')+'/api/mesh/relay');
  writeFileSync(join(second.cwd,'hello.txt'),'verified device content');
  const ca=first.run(['connect','--max-reconnects','0']);
  const cb=second.run(['connect','--allow-root',second.cwd,'--auto-approve-readonly','--max-reconnects','0']);
  await waitFor(async()=>{
    if(ca.child.exitCode!==null||cb.child.exitCode!==null)throw Error((ca.err+cb.err).slice(0,180));
    return (await (await cloud.send('/api/devices',owner)).json()).devices.filter(d=>d.online).length===2;
  });
  const listing=JSON.parse(await first.call(['devices','list','--json']));
  assert.equal(listing.devices.length,2);
  ca.child.kill('SIGINT');
  await waitFor(()=>ca.child.exitCode!==null);
  const controller=await cloud.connect(a);
  controller.send({type:'task_dispatch',taskId:'read-me',deviceId:b.id,expiresAt:Date.now()+10000,
    ephemeral:false,capability:'filesystem',requiredCapabilities:['filesystem'],operation:'read',
    summary:'Read fixture',payload:{path:join(second.cwd,'hello.txt')}});
  const receipt=await controller.read('task_terminal');
  assert.equal(receipt.status,'completed',receipt.errorMessage);
  assert.match(JSON.stringify(receipt.output),/verified device content/);
  await first.call(['devices','revoke',b.id]);
  await waitFor(()=>cb.child.exitCode!==null);
  const replay=second.run(['connect','--max-reconnects','0']);
  await waitFor(()=>replay.child.exitCode!==null);
  assert.notEqual(await replay.done,0);
  assert.equal((cb.err+cb.out+replay.err+replay.out).includes(b.token),false);
});
