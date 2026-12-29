import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {DatabaseSync} from 'node:sqlite';
import vm from 'node:vm';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8');
const code=process.env.PM_HISTORY_JS?readFileSync(process.env.PM_HISTORY_JS,'utf8'):read('../web/pm-conversation.js');
const rust=process.env.PM_HISTORY_RUST?readFileSync(process.env.PM_HISTORY_RUST,'utf8'):read('../src/service/relay/pm_history/read.rs');
const sql=rust.match(/"SELECT task_id AS taskId,updated AS updatedAt,project,device,state,objective[\s\S]*?LIMIT 3[01]"/u)?.[0].slice(1,-1);
const fn=code.slice(code.indexOf('function pmTicketLink('),code.indexOf('\nstopButton().onclick'));
function setup(messageCount,waitForFetch=async()=>{}){
  const db=new DatabaseSync(':memory:');
  db.exec('CREATE TABLE pm_console_tickets(desk TEXT,task_id TEXT,updated INTEGER,project TEXT,device TEXT,state TEXT,objective TEXT)');
  const insert=db.prepare('INSERT INTO pm_console_tickets VALUES(?,?,?,?,?,?,?)');
  for(let i=1;i<=41;i++)insert.run('desk','t'+String(i).padStart(3,'0'),100,'p','','accepted','draft '+i);
  const nodes=new Map();
  function node(id){
    if(!nodes.has(id))nodes.set(id,{value:'',hidden:false,children:[],append(...x){this.children.push(...x);},replaceChildren(...x){this.children=x;},get childElementCount(){return this.children.length;},setAttribute(){}});
    return nodes.get(id);
  }
  const urls=[];
  const context=vm.createContext({URLSearchParams,Date,AbortSignal,usable:()=>true,accountHeaders:()=>({}),pmText:a=>a,
    document:{getElementById:node,createDocumentFragment:()=>node('fragment'),createElement:()=>({append(){},setAttribute(){}})},
    fetch:async url=>{
      const p=new URL('http://localhost'+url).searchParams;urls.push(p);await waitForFetch(urls.length);
      const before=Number(p.get('before')||messageCount+1);
      const messages=p.get('messages')==='0'?[]:Array.from({length:messageCount},(_,i)=>({seq:messageCount-i,at:100,text:'message'})).filter(m=>m.seq<before).slice(0,31);
      const more=messages.length>30;messages.splice(30);
      const args=['desk',Number(p.get('from')||0),Number(p.get('to')||Number.MAX_SAFE_INTEGER),p.get('q')||'',p.get('project')||'',p.get('state')||'',p.get('device')||''];
      if(sql.includes('?8'))args.push(p.get('ticketBeforeId')||'',Number(p.get('ticketBeforeUpdated')||Number.MAX_SAFE_INTEGER));
      const tickets=p.get('tickets')==='0'?[]:db.prepare(sql).all(...args);
      const ticketMore=tickets.length>30;tickets.splice(30);
      const last=tickets.at(-1);
      return {ok:true,json:async()=>({messages,tickets,before:more?messages.at(-1).seq:null,ticketBefore:ticketMore?{updatedAt:last.updatedAt,taskId:last.taskId}:null,revision:1})};
    }});
  vm.runInContext('let historyGeneration=0,historyBusy=false,archived=[],archivedTickets=[],historyRevision=0,archiveCursor=null,ticketCursor=null,archiveFilters=null;'+fn,context);
  return {context,node,db,urls,run:expr=>vm.runInContext(expr,context)};
}

test('independent pages cover 41 equal-time tickets with zero or 65 messages',async()=>{
  for(const count of [0,65]){
    const h=setup(count);await h.run('readHistory(true)');
    assert.equal(h.node('pm-history-tickets-more').hidden,false);
    assert.equal(h.node('pm-history-more').hidden,count===0);
    await h.run("readHistory(false,'tickets')");
    assert.equal(h.run('archivedTickets.length'),41);assert.equal(h.node('pm-history-tickets-more').hidden,true);
    assert.equal(h.run('new Set(archivedTickets.map(t=>t.taskId)).size'),41);
    if(count){await h.run("readHistory(false,'messages')");await h.run("readHistory(false,'messages')");assert.equal(h.run('archived.length'),65);assert.equal(h.node('pm-history-more').hidden,true);}
    assert.equal(h.urls[1].get('messages'),'0');
    h.db.close();
  }
});

test('updates are deduplicated and a new search resets both cursors',async()=>{
  const h=setup(0);await h.run('readHistory(true)');
  h.db.prepare('UPDATE pm_console_tickets SET updated=90 WHERE task_id=?').run('t041');
  await h.run("readHistory(false,'tickets')");
  assert.equal(h.run('new Set(archivedTickets.map(t=>t.taskId)).size'),h.run('archivedTickets.length'));
  h.node('pm-history-project').value='missing';await h.run('readHistory(true)');
  assert.equal(h.run('archivedTickets.length'),0);assert.equal(h.node('pm-history-tickets-more').hidden,true);
  assert.equal(h.urls.at(-1).has('ticketBeforeId'),false);h.db.close();
});


test('loading disables both page buttons and re-enables them after completion',async()=>{
  let release;
  const barrier=new Promise(resolve=>{release=resolve;});
  const h=setup(65,count=>count===2?barrier:Promise.resolve());
  await h.run('readHistory(true)');
  const first=h.run("readHistory(false,'messages')");
  assert.equal(h.node('pm-history-more').disabled,true);
  assert.equal(h.node('pm-history-tickets-more').disabled,true);
  await h.run("readHistory(false,'tickets')");
  assert.equal(h.urls.length,2);
  release();await first;
  assert.equal(h.node('pm-history-more').disabled,false);
  await h.run("readHistory(false,'tickets')");
  assert.equal(h.run('archivedTickets.length'),41);h.db.close();
});


test('a new search supersedes an in-flight page without being overwritten',async()=>{
  let release;
  const barrier=new Promise(resolve=>{release=resolve;});
  const h=setup(65,count=>count===2?barrier:Promise.resolve());
  await h.run('readHistory(true)');
  const old=h.run("readHistory(false,'messages')");
  h.node('pm-history-project').value='missing';
  await h.run('readHistory(true)');
  release();await old;
  assert.equal(h.run('archivedTickets.length'),0);
  assert.equal(h.node('pm-history-more').disabled,false);
  assert.equal(h.urls.at(-1).get('project'),'missing');h.db.close();
});

test('message-only results can be paged without a ticket cursor',async()=>{
  const h=setup(65);h.db.exec('DELETE FROM pm_console_tickets');
  await h.run('readHistory(true)');
  assert.equal(h.node('pm-history-tickets-more').hidden,true);
  assert.equal(h.node('pm-history-more').hidden,false);
  await h.run("readHistory(false,'messages')");
  await h.run("readHistory(false,'messages')");
  assert.equal(h.run('archived.length'),65);
  assert.equal(h.run('archivedTickets.length'),0);
  assert.equal(h.node('pm-history-more').hidden,true);h.db.close();
});


test('local date input filters real ticket SQL at the expected instants',()=>{
  const times=['2026-12-18T17:00:00Z','2026-12-19T01:00:00Z','2026-12-19T12:00:00Z','2026-12-19T17:00:00Z','2026-12-20T03:00:00Z'];
  for(const [zone,expected] of [['UTC',['t2','t3','t4']],['Asia/Shanghai',['t1','t2','t3']],['America/New_York',['t3','t4','t5']]]){
    const script=`import vm from 'node:vm';
import {DatabaseSync} from 'node:sqlite';
const sql=${JSON.stringify(sql)};
const fn=${JSON.stringify(fn)};
${setup.toString()}
const h=setup(0);h.db.exec('DELETE FROM pm_console_tickets');
const insert=h.db.prepare('INSERT INTO pm_console_tickets VALUES(?,?,?,?,?,?,?)');
${JSON.stringify(times)}.forEach((time,i)=>insert.run('desk','t'+(i+1),Date.parse(time),'p','','accepted','draft'));
h.node('pm-history-from').value='2026-12-19';h.node('pm-history-to').value='2026-12-19';
await h.run('readHistory(true)');
process.stdout.write(JSON.stringify(Array.from(h.run('archivedTickets.map(t=>t.taskId)')).sort()));
h.db.close();`;
    const actual=JSON.parse(execFileSync(process.execPath,['--input-type=module','-e',script],{env:{...process.env,TZ:zone},encoding:'utf8'}));
    assert.deepEqual(actual,expected);
  }
});
