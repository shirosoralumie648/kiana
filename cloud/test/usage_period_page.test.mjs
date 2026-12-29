import {test} from 'node:test';
import assert from 'node:assert/strict';

class Element {
  constructor() { this.children=[]; this.events={}; this.dataset={}; this.textContent=''; }
  append(...items) { this.children.push(...items); }
  replaceChildren(...items) { this.children=items; }
  setAttribute() {}
  addEventListener(name, handler) { this.events[name]=handler; }
  createCaption() { const el=new Element(); this.append(el); return el; }
  createTHead() { const el=new Element(); this.append(el); return el; }
  createTBody() { const el=new Element(); this.append(el); return el; }
  insertRow() { const el=new Element(); this.append(el); return el; }
  insertCell() { const el=new Element(); this.append(el); return el; }
}

test('用量页所示周期、比较请求与 CSV 范围一致', async () => {
  const now = Date.parse('2026-12-29T12:00:00Z');
  const originalNow = Date.now;
  Date.now = () => now;
  const nodes = Object.fromEntries(['period','comparison-mode','timezone','dimension','dates','state','summary',
    'comparison','trend','table','download','breakdown','protocols','filters','requests','limit','reset','stats','quota']
    .map(id => [id,new Element()]));
  nodes.period.value='7'; nodes['comparison-mode'].value='aligned'; nodes.timezone.value='utc'; nodes.dimension.value='model';
  globalThis.document={documentElement:{lang:'zh-CN'},getElementById:id=>nodes[id],createElement:()=>new Element()};
  globalThis.location={origin:'https://example.test'};
  Object.defineProperty(globalThis,'navigator',{value:{onLine:true},configurable:true});
  const calls=[];
  const totals = {requests:1,succeeded:1,inputTokens:0,outputTokens:0,cacheReadTokens:0,cacheWriteTokens:0,
    reasoningTokens:0,costMicros:0,unknownCost:0,searchUses:0,searchCostMicros:0,unknownSearch:0,
    unknownSearchCost:0,unverifiedSearchCost:0};
  globalThis.fetch=async url=>{
    calls.push(new URL(url));
    const path = url.pathname;
    const body = path === '/api/usage/history' ? {totals:{...totals},previous:{...totals},rows:[],resetAt:now} :
      path === '/api/usage' ? {today:{requests:1},limit:100,resetAt:now} : {windows:[]};
    return {ok:true,status:200,json:async()=>body};
  };
  try {
    await import('../web/usage.js');
    for (let i=0;i<20 && nodes.download.hidden !== false;i++) await new Promise(resolve=>setImmediate(resolve));
    const histories=calls.filter(url=>url.pathname==='/api/usage/history');
    assert.equal(histories.length,2);
    const [current, previous]=histories.map(url=>Object.fromEntries(url.searchParams));
    assert.equal(Number(current.to),now);
    assert.equal(Number(current.to)-Number(current.from),156*3_600_000);
    assert.equal(Number(previous.to)-Number(previous.from),156*3_600_000);
    assert.equal(Number(current.from)-Number(previous.from),7*86_400_000);
    const exported=new URL(nodes.download.href,'https://example.test');
    assert.equal(exported.searchParams.get('from'),current.from);
    assert.equal(exported.searchParams.get('to'),current.to);
    assert.match(nodes.comparison.children[0].textContent,/今天截至.*上一期按相同时刻截取/);
    nodes.period.value='90';
    nodes.period.events.change();
    for (let i=0;i<20 && nodes.download.hidden !== false;i++) await new Promise(resolve=>setImmediate(resolve));
    const fallback=calls.filter(url=>url.pathname==='/api/usage/history').at(-1);
    assert.equal(Number(fallback.searchParams.get('to')),Date.parse('2026-12-29T00:00:00Z'));
    assert.match(nodes.comparison.children[0].textContent,/明细可能已清理/);
    assert.equal(new URL(nodes.download.href,'https://example.test').searchParams.get('to'),fallback.searchParams.get('to'));

  } finally {
    Date.now=originalNow;
  }
});
