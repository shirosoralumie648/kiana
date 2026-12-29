// Exercise the browser controller with a lost edit response; no model or server is started.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('../crates/kiana-server/src/daemon/desk/dispatch.js',import.meta.url),'utf8');
function harness(recoverOk) {
  class Element {
    constructor(text='') { this.textContent=text; this.children=[]; this.open=false; }
    append(...nodes) { this.children.push(...nodes); }
    replaceChildren(...nodes) { this.children=nodes; }
    showModal() { this.open=true; }
    close() { this.open=false; }
    setAttribute() {}
  }
  const els = new Map();
  const $ = key => { if (!els.has(key)) els.set(key,new Element()); return els.get(key); };
  const node = (_tag,text='') => new Element(text);
  const calls = [], warnings = [];
  const card = {project:'p',objective:'原目标',linked:true,checks:['检查一'],checkItems:[{id:'c1',text:'检查一'}],
    objectiveItem:{id:'goal',text:'原目标'},after:[],coverage:[],opinions:[]};
  const data = {card,revision:7,token:'old',recoveryToken:'recovery',policy:null,deferred:false};
  const current = () => ({connection:1,view:{revision:7,pending:null,portfolio:{tickets:[]}}});
  const request = async (_path,fields) => {
    calls.push(fields);
    if (fields.action === 'preview') return {ok:true,json:async()=>data};
    if (fields.action === 'edit') throw new Error('response lost after edit');
    if (fields.action === 'recover') return recoverOk
      ? {ok:true,json:async()=>({...data,token:'new',card:{...card,objective:'新目标',objectiveItem:{id:'goal',text:'新目标'}}})}
      : {ok:false,status:409};
    if (fields.action === 'resolve') return {ok:true,json:async()=>({message:'已入队'})};
    throw new Error('unexpected request');
  };
  const sandbox = {window:{prompt:()=> '新目标',confirm:()=>true},document:{createElement:()=>new Element()},
    TextEncoder,requestAnimationFrame:()=>{},console};
  vm.runInNewContext(source+'\nthis.setup = setupDispatch;',sandbox);
  sandbox.setup({$,node,pair:()=>node('p'),request,refresh:async()=>{},current,disconnect:()=>{},draft:()=>{},
    plan:()=>{},composing:()=>false,warn:s=>warnings.push(s),run:()=>{},project:()=>{}});
  const click = async fn => { fn(); await new Promise(resolve=>setImmediate(resolve)); };
  const button = (key,text) => $(key).children.find(x=>x.textContent===text);
  return {$,calls,warnings,click,button};
}

test('lost edit response reloads the current card before any confirmation',async()=>{
  const h = harness(true);
  await h.click(()=>h.$('#dispatch-review').onclick());
  await h.click(()=>h.button('#dispatch-body','修改目标').onclick());
  assert.equal(h.calls[1].action,'edit');
  assert.deepEqual({...h.calls[2]},{action:'recover',revision:7,recovery_token:'recovery'});
  assert.match(h.$('#dispatch-status').textContent,/重新读取/);
  assert.ok(h.$('#dispatch-body').children.some(x=>x.textContent==='新目标'));
  await h.click(()=>h.button('#dispatch-actions','仅加入清单').onclick());
  assert.equal(h.calls[3].token,'new');
  assert.equal(h.calls[3].choice,'queue');
});

test('failed recovery closes the card and explains the unknown result',async()=>{
  const h = harness(false);
  await h.click(()=>h.$('#dispatch-review').onclick());
  await h.click(()=>h.button('#dispatch-body','修改目标').onclick());
  assert.equal(h.$('#dispatch-dialog').open,false);
  assert.match(h.warnings.at(-1),/编辑结果不明/);
  assert.equal(h.calls.some(c=>c.action==='resolve'),false);
});
