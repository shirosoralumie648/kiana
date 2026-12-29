import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import test from 'node:test';

const source=readFileSync(process.env.PMP_SOURCE || 'crates/kiana-server/src/daemon/desk/pmp.js','utf8');
const workPmp=runInNewContext(source+'\nworkPmp');
const element=(text='')=>({text,children:[],append(...items){this.children.push(...items);},
  querySelector(){return this.messages ||= element();}});
const content=e=>[e.text,...e.children.map(content)].join(' ');
function report(ids, rows=[]) {
  const prefix='你已停止团队后续工作。已接单的项目须在现场停止 · ';
  const run={id:'run',team:'team',cancelled:true,paused:false,handoffs:['步骤'],
    flow:{steps:[{id:'step',project:'demo',after:[]},{id:'queued',project:'other',after:[]}]},
    stages:[{ticket:'one'},{ticket:'two'}],
    events:ids.length?[{note:prefix+ids.join('、')}]:[{note:'你已停止任务'}]};
  let opened;
  const a={s:{staff:{team:'team',scope:{kind:'checkpoint',run:'run',step:'step'}},data:{runs:[run],teams:[]}},
    node:(_tag,text)=>element(text),box:(_cls,...items)=>{const e=element();e.append(...items);return e;},
    btn:(label,fn)=>Object.assign(element(label),{click:fn}),heading:()=>element(),
    current:()=>({portfolio:{tickets:rows}}),ticket:id=>{opened=id;},
    teams:{chat:()=>element()}};
  const page=workPmp(a).page(), facts=page.children[0].messages.children[0];
  return {text:content(facts),facts,opened:()=>opened};
}
test('stopped report distinguishes queued, accepted, unavailable and later completed',()=>{
  assert.match(report([]).text,/团队不再安排后续步骤/);
  assert.doesNotMatch(report([]).text,/被接走/);
  const unknown=report(['one']);
  assert.match(unknown.text,/1 张单被接走.*demo.*one.*尚未确认停止/);
  assert.doesNotMatch(unknown.text,/项目 other|工单 two/);
  unknown.facts.children.at(-1).click();
  assert.equal(unknown.opened(),'one');
  for (const [state,label] of [['running','执行中'],['accepted','已验收']]) {
    const view=report(['one'],[{id:'one',project:'demo',assignment:{run:'run'},state,updatedAtMs:1700000000000}]);
    assert.match(view.text,new RegExp('账本最后记录：'+label));
    assert.match(view.text,/2023/);
  }
  assert.match(report(['one'],[{id:'one',project:'other',assignment:{run:'run'},state:'running',updatedAtMs:1}]).text,/尚未确认停止/);
});
