import assert from 'node:assert/strict';
import {randomBytes} from 'node:crypto';
import {test} from 'node:test';
import {startCloud} from './fixture.mjs';

const hex = () => randomBytes(32).toString('hex');
const sealed = () => Buffer.concat([Buffer.from('KBA1'),randomBytes(64)]);
const failure = async response => [response.status,(await response.json()).error];

test('full private backup storage recovers after deleting an old backup and rotating the vault',
  {timeout:120000},async t=>{
  // Small but real Worker quota. Real D1/R2 bytes, synthetic ciphertext only.
  const cloud=await startCloud(t,{BACKUP_TEST_LIMIT_BYTES:'72'});
  const owner=await cloud.browser();
  const stranger=await cloud.browser(543);
  const device=await cloud.enroll(owner.cookie,'synthetic backup device');
  const project=hex(), first=hex(), second=hex(), oldVault=hex(), newVault=hex();
  const part=(stream,vault,final='1')=>cloud.send('/api/backups/'+stream+'/0',{
    method:'PUT',token:device.token,body:sealed(),
    headers:{'content-type':'application/octet-stream','x-kiana-vault':vault,
      'x-kiana-project':project,'x-kiana-tag':hex(),'x-kiana-previous':'0'.repeat(64),'x-kiana-final':final}
  });
  const read=async auth=>(await (await cloud.send('/api/backups/manage',auth)).json());
  assert.equal((await part(first,oldVault)).status,201);
  assert.equal((await part(second,oldVault,'0')).status,201);
  assert.deepEqual(await failure(await part(hex(),oldVault)),[409,'backup_capacity_reached']);
  const full=await read(owner);
  assert.equal(full.usedBytes,72);
  assert.equal(full.limitBytes,72);
  assert.equal(full.completed,1);
  assert.equal(full.incomplete,1);
  assert.equal(full.items.length,2);
  assert.equal((await read(stranger)).items.length,0);
  const remove=(auth,id,body)=>cloud.send('/api/backups/manage/'+id,{...auth,method:'DELETE',data:body});
  const id=full.items.find(item=>item.complete).id;
  assert.equal((await remove(owner,id,{confirm:'wrong'})).status,400);
  assert.equal((await remove(stranger,id,{confirm:'delete'})).status,404);
  assert.equal((await remove({...owner,headers:{origin:'https://external.invalid'}},id,{confirm:'delete'})).status,403);
  assert.equal((await remove(owner,id,{confirm:'delete'})).status,204);
  assert.equal((await cloud.send('/api/backups/'+first+'/0',{token:device.token})).status,404);
  assert.equal((await part(hex(),oldVault)).status,201);
  assert.deepEqual(await failure(await part(hex(),newVault)),[409,'backup_vault_mismatch']);
  assert.equal((await remove(owner,'all',{confirm:'reset'})).status,204);
  assert.equal((await read(owner)).usedBytes,0);
  const next=hex();
  assert.equal((await part(next,newVault)).status,201);
  assert.equal((await cloud.send('/api/backups/'+next+'/0',{token:device.token})).status,200);
  assert.equal((await read(owner)).items.length,1);
});

test('backup reset and an overlapping append never leave a published remainder',
  {timeout:120000},async t=>{
  const cloud=await startCloud(t);
  const owner=await cloud.browser();
  const device=await cloud.enroll(owner.cookie,'synthetic racing uploader');
  const vault=hex(), project=hex(), stream=hex(), tag=hex();
  const append=(index, previous, current)=>cloud.send('/api/backups/'+stream+'/'+index,{
    method:'PUT',token:device.token,body:sealed(),
    headers:{'content-type':'application/octet-stream','x-kiana-vault':vault,
      'x-kiana-project':project,'x-kiana-tag':current,'x-kiana-previous':previous,'x-kiana-final':'0'}
  });
  assert.equal((await append(0,'0'.repeat(64),tag)).status,201);
  const [revision,reset]=await Promise.all([
    append(1,tag,hex()),
    cloud.send('/api/backups/manage/all',{...owner,method:'DELETE',data:{confirm:'reset'}})
  ]);
  assert.ok([201,409].includes(revision.status));
  assert.equal(reset.status,204);
  assert.equal((await cloud.send('/api/backups/'+stream+'/0',{token:device.token})).status,404);
  assert.equal((await cloud.send('/api/backups/'+stream+'/1',{token:device.token})).status,404);
  const snapshot=await (await cloud.send('/api/backups/manage',owner)).json();
  assert.equal(snapshot.usedBytes,0);
  assert.equal(snapshot.items.length,0);
});

test('opt-in retention prunes only excess completed versions of the same marked family',
  {timeout:120000},async t=>{
  const cloud=await startCloud(t);
  const owner=await cloud.browser();
  const device=await cloud.enroll(owner.cookie,'synthetic retention uploader');
  const family=hex(), vault=hex(), project=hex();
  const put=(stream, mark, final='1')=>cloud.send('/api/backups/'+stream+'/0',{
    method:'PUT',token:device.token,body:sealed(),
    headers:{'content-type':'application/octet-stream','x-kiana-vault':vault,
      'x-kiana-project':project,'x-kiana-tag':hex(),'x-kiana-previous':'0'.repeat(64),
      'x-kiana-final':final,...(mark?{'x-kiana-backup-family':mark}:{})}
  });
  const fresh=await (await cloud.send('/api/backups/manage',owner)).json();
  assert.equal(fresh.maxVersions,0);
  const policy=await cloud.send('/api/backups/manage/retention',{
    ...owner,method:'PUT',data:{maxVersions:2}
  });
  assert.equal(policy.status,204);
  const unrelated=hex(), incomplete=hex(), ordinary=hex();
  assert.equal((await put(unrelated,hex())).status,201);
  assert.equal((await put(incomplete,family,'0')).status,201);
  assert.equal((await put(ordinary,null)).status,201);
  const completed=[hex(),hex(),hex()];
  for(const id of completed) assert.equal((await put(id,family)).status,201);
  const snapshot=await (await cloud.send('/api/backups/manage',owner)).json();
  assert.equal(snapshot.maxVersions,2);
  assert.equal(snapshot.completed,4);
  assert.equal(snapshot.incomplete,1);
  assert.equal(snapshot.items.filter(row=>completed.includes(row.id)).length,2);
  for(const id of [unrelated,incomplete,ordinary]) assert.ok(snapshot.items.some(row=>row.id===id));
});
