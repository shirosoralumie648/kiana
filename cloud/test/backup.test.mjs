import { test } from 'node:test';
import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { startCloud } from './fixture.mjs';

export function stubPart() {
  return {
    stream: randomBytes(32).toString('hex'),
    headers: {
      'content-type':'application/octet-stream',
      'x-kiana-vault':randomBytes(32).toString('hex'),
      'x-kiana-project':randomBytes(32).toString('hex'),
      'x-kiana-tag':randomBytes(32).toString('hex'),
      'x-kiana-previous':'0'.repeat(64),
      'x-kiana-final':'1'
    },
    body:Buffer.concat([Buffer.from('KBA1'),randomBytes(64)])
  };
}

test('backup publication is contiguous, account bound, and safe against racing writes',
  {timeout:120000},async t=>{
  const f=await startCloud(t);
  const {cookie}=await f.browser();
  const a=await f.enroll(cookie,'device A');
  const b=await f.enroll((await f.browser(541)).cookie,'device B');
  const token=a.token;
  const {stream,headers,body}=stubPart();
  const path='/api/backups/'+stream+'/';
  const send=(seq,overrides={})=>f.send(path+seq,{method:'PUT',headers,body,token,...overrides});
  assert.equal((await f.send('/api/backups')).status,401);
  assert.equal((await send(0,{token:null,cookie})).status,403);
  assert.equal((await send(0,{body:Buffer.from('ordinary message in plaintext')})).status,400);
  const before={...headers,'x-kiana-final':'0'};
  const raced=await Promise.all([send(0,{headers:before}),send(0,{headers:before})]);
  assert.deepEqual(raced.map(r=>r.status).sort(),[201,409]);
  const list=async auth=>(await (await f.send('/api/backups',auth)).json()).items;
  assert.deepEqual(await list({token:b.token}),[]);
  assert.deepEqual(await list({cookie}),[]);
  const [partial]=await list({token});
  assert.equal(partial.parts,1);
  assert.equal(partial.committed,0);
  assert.equal(partial.length,body.length-32);
  const next={...headers,'x-kiana-previous':partial.tag,'x-kiana-tag':'a'.repeat(64)};
  assert.equal((await send(2,{headers:next})).status,409);
  assert.equal((await send(1,{headers:{...next,'x-kiana-vault':'b'.repeat(64)}})).status,409);
  assert.equal((await send(1,{headers:next})).status,201);
  const [complete]=await list({token});
  assert.equal(complete.committed,2);
  assert.equal(complete.tag,next['x-kiana-tag']);
  assert.equal(complete.length,2*partial.length);
  assert.deepEqual(Object.keys((await list({cookie}))[0]),['updatedAt']);
  assert.equal((await f.send(path+0,{token:b.token})).status,404);
  assert.equal((await f.send(path+0,{cookie})).status,403);
  const downloaded=await f.send(path+0,{token});
  assert.equal(downloaded.status,200);
  assert.deepEqual(Buffer.from(await downloaded.arrayBuffer()),body);
  assert.equal(downloaded.headers.get('x-kiana-final'),'0');
});
