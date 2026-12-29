import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';

const source=readFileSync(process.env.PM_HISTORY_SOURCE || new URL('../web/pm-conversation.js',import.meta.url),'utf8');
const functionSource=source.slice(source.indexOf('function setHistoryBusy('),source.indexOf('\nstopButton().onclick'));

async function queryLocal(from,to){
  const values={ 'pm-history-from':from, 'pm-history-to':to };
  const nodes=new Map();
  const node=id=>{
    if(!nodes.has(id))nodes.set(id,{value:values[id]||'',hidden:false,replaceChildren(){},childElementCount:0});
    return nodes.get(id);
  };
  const urls=[];
  const context=vm.createContext({URLSearchParams,Date,AbortSignal,usable:()=>true,accountHeaders:()=>({}),pmText:a=>a,
    document:{getElementById:node,createDocumentFragment:()=>({append(){}})},
    fetch:async url=>{urls.push(new URL('http://localhost'+url));return {ok:true,json:async()=>({messages:[],tickets:[],before:5,revision:1})};}});
  vm.runInContext('let historyGeneration=0, historyBusy=false, archived=[], archivedTickets=[], historyRevision=0, archiveCursor=null, archiveFilters=null;'+functionSource,context);
  await vm.runInContext('readHistory(true)',context);
  node('pm-history-from').value='2027-01-01';
  node('pm-history-search').value='new query';
  node('pm-history-device').value='new device';
  await vm.runInContext('readHistory()',context);
  return urls.map(url=>[...url.searchParams]);
}
function query(tz,from,to){
  const script=`import vm from 'node:vm';
const functionSource=${JSON.stringify(functionSource)};
${queryLocal.toString()}
process.stdout.write(JSON.stringify(await queryLocal(${JSON.stringify(from)},${JSON.stringify(to)})));`;
  return JSON.parse(execFileSync(process.execPath,['--input-type=module','-e',script],{env:{...process.env,TZ:tz},encoding:'utf8'})).map(entries=>new URLSearchParams(entries));
}

test('local day ranges match displayed days and remain fixed while paging',async()=>{
  const instants=['2026-12-18T17:00:00Z','2026-12-19T01:00:00Z','2026-12-19T12:00:00Z','2026-12-19T17:00:00Z','2026-12-20T03:00:00Z'].map(Date.parse);
  for(const [zone,expected] of [['UTC',[1,2,3]],['Asia/Shanghai',[0,1,2]],['America/New_York',[2,3,4]]]){
    const [first,next]=await query(zone,'2026-12-19','2026-12-19');
    assert.deepEqual(instants.flatMap((ms,i)=>ms>=Number(first.get('from'))&&ms<=Number(first.get('to'))?[i]:[]),expected);
    assert.equal(first.get('from'),next.get('from'));assert.equal(first.get('to'),next.get('to'));
    assert.equal(next.get('before'),'5');
    assert.equal(next.get('q'),first.get('q'));assert.equal(next.get('device'),first.get('device'));
  }
});

test('midnight boundaries, month change, open ends and daylight saving',async()=>{
  const [spring]=await query('America/New_York','2026-03-08','2026-03-08');
  assert.equal(Number(spring.get('to'))+1-Number(spring.get('from')),23*3600000);
  const [fall]=await query('America/New_York','2026-11-01','2026-11-01');
  assert.equal(Number(fall.get('to'))+1-Number(fall.get('from')),25*3600000);
  const [end]=await query('UTC','','2026-02-28');
  assert.equal(end.has('from'),false);assert.equal(Number(end.get('to'))+1,Date.parse('2026-03-01T00:00:00Z'));
  const [start]=await query('UTC','2026-03-01','');
  assert.equal(Number(start.get('from')),Date.parse('2026-03-01T00:00:00Z'));assert.ok(Number(start.get('to'))>=Date.now());
});
