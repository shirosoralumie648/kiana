import assert from 'node:assert/strict';
import {test} from 'node:test';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {appendFileSync,existsSync,mkdirSync,readFileSync,readdirSync,statSync,symlinkSync,writeFileSync} from 'node:fs';
import {setup} from './model_fixture.mjs';
import {terminal} from './terminal.mjs';
import {waitFor} from './fixture.mjs';

const raw=path=>readFileSync(path,'utf8');
const tree=root=>readdirSync(root,{recursive:true,withFileTypes:true})
  .filter(row=>row.isFile()).map(row=>join(row.parentPath,row.name));
const sessionFiles=cli=>tree(join(cli.dir,'sessions')).filter(p=>p.endsWith('.jsonl'));
const call=async(cli,...args)=>JSON.parse(await cli.call(['backup',...args,'--json']));
const fail=async(cli,args,pattern)=>{
  const proc=cli.run(args);
  proc.child.stdin.end();
  await waitFor(()=>proc.child.exitCode!==null,30000);
  assert.notEqual(await proc.done,0);
  assert.match(proc.err,pattern);
  assert.doesNotMatch(proc.out+proc.err,/kds1\.|KIANA-RECOVERY-V1/);
};

// Only inject faults at the transport boundary, after the actual Worker
// has persisted the chunk. Never add back doors to the service under test.
async function network(t,f){
  const fault={writes:[],drop:false,tamper:false};
  const proxy=createServer(async(req,res)=>{
    try {
      const chunks=[];
      for await (const item of req) chunks.push(item);
      const payload=Buffer.concat(chunks);
      const headers={...req.headers};
      for (const name of ['connection','host','transfer-encoding','content-length','accept-encoding']) delete headers[name];
      const r=await fetch(f.origin+req.url,{method:req.method,headers,body:payload.length?payload:undefined,redirect:'manual'});
      const sent=Object.fromEntries(r.headers);
      for (const name of ['connection','content-length','content-encoding','transfer-encoding']) delete sent[name];
      let data=Buffer.from(await r.arrayBuffer());
      if (req.url.startsWith('/api/backups/') && req.method==='PUT' && r.ok){
        fault.writes.push({path:req.url,payload});
        if (fault.drop) {
          fault.drop=false;
          res.destroy();
          return;
        }
      }
      if (req.url.startsWith('/api/backups/') && req.method==='GET' && r.ok && fault.tamper){
        data[data.length-1]^=1;
      }
      if (sent['content-type']?.startsWith('application/json')){
        data=Buffer.from(data.toString().replaceAll(f.origin,fault.origin));
      }
      res.writeHead(r.status,sent);
      res.end(data);
    } catch {
      res.destroy();
    }
  });
  proxy.listen(0,'127.0.0.1');
  await once(proxy,'listening');
  t.after(()=>{proxy.closeAllConnections();proxy.close();});
  fault.origin='http://127.0.0.1:'+proxy.address().port;
  return fault;
}

test('two real CLI homes encrypt, retry after a lost ACK, recover and resume a conversation',
  {skip:!process.env.KIANA_TEST_BIN,timeout:240000},async t=>{
  const f=await setup(t,12);
  const net=await network(t,f);
  const owner=await f.browser();
  const a=terminal(t,net.origin,'Backup source');
  const b=terminal(t,net.origin,'New device');
  const account=await a.login(f,owner);
  await b.login(f,owner);
  const [check,now]=['status','now'];
  assert.equal((await call(a,check)).enabled,false);
  await fail(a,['backup',now],/关闭/);
  await a.call(['config','set','backup.enabled','true']);
  const prompt='CLOUD_TEXT_FROM_A';
  assert.match(await a.call(['--model','kiana/sky-chat','-p',prompt]),/Kiana 对话成功/);
  assert.equal(net.writes.length,1,'automatic upload on exit');
  const first=(await call(a,check)).items[0];
  assert.equal(first.committed,1);
  assert.equal((await call(a,now)).bytes,0);
  const [journal]=sessionFiles(a);
  const original=raw(journal).trim().split('\n').map(JSON.parse);
  const sid=original[0].id;
  const secret='DEVICE_ONLY_SHOULD_NEVER_ENTER_THE_ENCRYPTED_TRANSCRIPT';
  const row=(id,parentId,role,text,extra={})=>JSON.stringify({type:'message',id,parentId,
    timestamp:new Date().toISOString(),message:{role,content:[{type:'text',text}],timestamp:Date.now()},...extra})+'\n';
  appendFileSync(journal,row('a001',original.at(-1).id,'system',secret)+
    row('a002','a001','user',secret,{layer:'device_local'})+
    row('a003','a002','assistant',secret,{ephemeral:true})+
    row('a004','a003','user','SECOND_TEXT_FROM_A'));
  writeFileSync(join(a.dir,'device-only.json'),secret);
  const second=await call(a,now);
  assert.equal(second.changed,1);
  assert.ok(second.bytes>0 && second.bytes<first.bytes);
  assert.equal((await call(a,check)).items[0].parts,2);
  const key=join(a.home,'backup-recovery');
  await a.call(['backup','key','export',key]);
  assert.equal(statSync(key).mode & 0o077,0);
  await fail(a,['backup','key','export',key],/覆盖/);
  await fail(b,['backup','restore'],/密钥/);
  await b.call(['backup','key','import',key]);
  net.tamper=true;
  await fail(b,['backup','restore'],/完整性/);
  assert.ok(!existsSync(join(b.dir,'sessions'))||!sessionFiles(b).length);
  net.tamper=false;
  const restored=await call(b,'restore',sid);
  assert.equal(restored.restored,1);
  const contents=raw(restored.files[0]);
  assert.match(contents,/CLOUD_TEXT_FROM_A/);
  assert.match(contents,/SECOND_TEXT_FROM_A/);
  assert.ok(contents.includes(b.cwd));
  assert.ok(!contents.includes(a.cwd));
  assert.doesNotMatch(contents,/DEVICE_ONLY|mode_contract|kds1\.|toolCall/);
  await fail(b,['backup','restore'],/已有/);
  assert.equal((await call(b,'restore','--skip-existing')).restored,0);
  assert.equal(raw(restored.files[0]),contents);
  await promisify(execFile)('python3',['-B',fileURLToPath(new URL('restore.py',import.meta.url)),
    process.env.KIANA_TEST_BIN],{cwd:b.cwd,env:{...b.env,TERM:'xterm-256color'},timeout:70000});
  const turn=JSON.stringify(f.calls.at(-1).body.messages);
  assert.match(turn,/CLOUD_TEXT_FROM_A/);
  assert.match(turn,/NEW_TURN_FROM_B/);
  assert.doesNotMatch(turn,/DEVICE_ONLY/);
  const copy=await call(b,'restore','--copy');
  assert.equal(copy.restored,1);
  assert.notEqual(copy.files[0],restored.files[0]);

  // Add a multi-part suffix, then lose the *first* ACK from R2.
  appendFileSync(journal,row('a005','a004','user','LARGE_TURN_'+ 'z'.repeat(540000)));
  net.drop=true;
  await fail(a,['backup',now],/连接/);
  const partial=(await call(a,check)).items[0];
  assert.equal(partial.committed,2);
  assert.equal(partial.parts,3);
  const after=await call(a,now);
  assert.ok(after.bytes<540000);
  assert.deepEqual(net.writes.map(w=>Number(w.path.split('/').pop())),[0,1,2,3,4]);
  assert.equal((await call(a,check)).items[0].committed,5);
  assert.equal((await call(a,now)).bytes,0);
  const final=await call(b,'restore',sid,'--copy');
  assert.match(raw(final.files[0]),/LARGE_TURN_zzzzz/);

  // Explicit registrations control the project filter. Only deliverables
  // and user-selected files can enter the artifact backup.
  await a.call(['work','link','demo']);
  mkdirSync(join(a.cwd,'deliverables'));
  writeFileSync(join(a.cwd,'deliverables','result.txt'),'REPORT_CIPHERTEXT_ONLY');
  writeFileSync(join(a.cwd,'other.txt'),secret);
  writeFileSync(join(a.cwd,'deliverables','unsafe.txt'),'API_KEY=DO_NOT_MIGRATE_THIS_VALUE');
  symlinkSync(join(a.cwd,'other.txt'),join(a.cwd,'deliverables','link.txt'));
  const set=(enabled,scope='projects')=>writeFileSync(join(a.dir,'settings.json'),
    JSON.stringify({backup:{enabled,scope,projects:['demo']}}));
  set(true);
  const scoped=await call(a,now);
  assert.ok(scoped.changed>=1);
  const ready=await call(b,'restore','demo','--copy');
  const report=ready.files.find(x=>x.endsWith('result.txt'));
  assert.ok(report);
  assert.equal(raw(report),'REPORT_CIPHERTEXT_ONLY');
  assert.ok(!ready.files.some(x=>x.endsWith('link.txt')||x.endsWith('unsafe.txt')));
  assert.ok(!existsSync(join(b.cwd,'deliverables')));
  const before=net.writes.length;
  set(false);
  await a.call(['--model','kiana/sky-chat','-p','AFTER_DISABLE']);
  await fail(a,['backup',now],/关闭/);
  assert.equal(net.writes.length,before);
  set(true);
  await fail(a,['--ephemeral','backup',now],/临时/);
  await fail(a,['--offline','backup',now],/离线/);
  await fail(a,['--no-config','backup',now],/临时/);
  assert.equal(net.writes.length,before);
  const forbidden=[prompt,secret,'REPORT_CIPHERTEXT_ONLY',sid,'SECOND_TEXT_FROM_A','KIANA-RECOVERY-V1',
    account.token,a.cwd,'LARGE_TURN_',raw(key).split('\n')[2]];
  for(const block of [...net.writes.map(w=>w.payload),...tree(f.state).map(file=>readFileSync(file))]){
    for (const sentinel of forbidden) assert.equal(block.includes(sentinel),false,'private data in service state');
  }
  assert.ok(net.writes.every(w=>w.payload.subarray(0,4).toString()==='KBA1'));
});

test('full backup keeps read and shell history in a real resumed request without replaying tools',
  {skip:!process.env.KIANA_TEST_BIN,timeout:150000},async t=>{
  const f=await setup(t,12);
  const owner=await f.browser();
  const a=terminal(t,f.origin,'Full source');
  const b=terminal(t,f.origin,'Full destination');
  await a.login(f,owner);
  await b.login(f,owner);
  const secret='sk-DO_NOT_MIGRATE_1234567890123456';
  const file=join(a.cwd,'example.md');
  writeFileSync(file,'READ_BEFORE_BACKUP\n'+secret+'\nfile '+file+'\n');
  f.tools.push({name:'read',id:'before_read',args:{path:file}},
    {name:'bash',id:'before_shell',args:{command:"printf 'SHELL_BEFORE_BACKUP\\n' && pwd"}});
  await a.call(['config','set','backup.content','full']);
  await a.call(['config','set','backup.enabled','true']);
  const status=await call(a,'status');
  assert.equal(status.content,'full');
  assert.equal(status.includeThinking,false);
  assert.match(await a.call(['--model','kiana/sky-chat','-p','CLOUD_TEXT_FROM_A']),/Kiana 对话成功/);
  assert.equal(f.tools.length,0);
  const sourceResults=f.calls.at(-1).body.messages.filter(m=>m.role==='tool');
  assert.equal(sourceResults.length,2);
  assert.match(JSON.stringify(sourceResults[0]),/READ_BEFORE_BACKUP/);
  assert.match(JSON.stringify(sourceResults[1]),/SHELL_BEFORE_BACKUP/);
  await call(a,'now');
  const key=join(a.home,'recovery');
  await a.call(['backup','key','export',key]);
  await b.call(['backup','key','import',key]);
  const imported=await call(b,'restore');
  assert.equal(imported.restored,1);
  const content=raw(imported.files[0]);
  assert(!content.includes(a.cwd));
  assert(content.includes(join(b.cwd,'example.md')));
  assert.doesNotMatch(content,/DO_NOT_MIGRATE/);
  const before=f.calls.length;
  await promisify(execFile)('python3',['-B',fileURLToPath(new URL('restore.py',import.meta.url)),
    process.env.KIANA_TEST_BIN,'--full'],{cwd:b.cwd,env:{...b.env,TERM:'xterm-256color'},timeout:75000});
  assert.equal(f.calls.length,before+1);
  const messages=f.calls.at(-1).body.messages;
  const calls=messages.flatMap(m=>m.tool_calls||[]);
  assert.deepEqual(calls.map(c=>c.function.name),['read','bash']);
  assert.equal(JSON.parse(calls[0].function.arguments).path,join(b.cwd,'example.md'));
  const results=messages.filter(m=>m.role==='tool');
  assert.deepEqual(results.map(m=>m.tool_call_id),calls.map(c=>c.id));
  assert.match(JSON.stringify(results[0]),/READ_BEFORE_BACKUP/);
  assert.match(JSON.stringify(results[1]),/SHELL_BEFORE_BACKUP/);
  assert(JSON.stringify(results[1]).includes(b.cwd));
  assert(!JSON.stringify(messages).includes(a.cwd));
  assert.doesNotMatch(JSON.stringify(messages),/DO_NOT_MIGRATE/);
  assert(!existsSync(join(b.cwd,'example.md')));
});
