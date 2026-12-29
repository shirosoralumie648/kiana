import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';
const js=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
const cards=readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8');
const between=(s,a,b)=>s.slice(s.indexOf(a),s.indexOf(b));
function context(){
  const els=new Map();
  const el=s=>{if(!els.has(s))els.set(s,{value:'',textContent:'',open:false});return els.get(s);};
  const c=vm.createContext({$:el,pmText:zh=>zh,Intl,Date,Number,String,document:{documentElement:{lang:'zh-CN'}},fact:text=>text});
  vm.runInContext(between(js,'let timeDraftZone=' ,'$(\'#composer\').onsubmit='),c);
  vm.runInContext(between(cards,'function timeVerifiable(time)','function contract(task)'),c);
  return {c,el,run:source=>vm.runInContext(source,c)};
}
test('time inputs distinguish earliest start from delivery deadline',()=>{
  const x=context();assert.equal(x.run('selectedTime()'),null);
  x.el('#pm-earliest').value='2099-01-02T08:00';
  let time=x.run('selectedTime()');assert.equal(time.earliestStart,new Date('2099-01-02T08:00').getTime());assert.equal(time.deadline,null);assert.ok(time.timezone);
  x.el('#pm-earliest').value='';x.el('#pm-deadline').value='2099-01-02T08:00';
  time=x.run('selectedTime()');assert.equal(time.earliestStart,null);assert.equal(time.deadline,new Date('2099-01-02T08:00').getTime());
  const facts=x.run('timeFacts(selectedTime())').join(' ');assert.match(facts,/最迟要交给我/);assert.match(facts,/2099/);assert.match(facts,new RegExp(time.timezone));assert.match(facts,/估不准/);assert.match(facts,/预算尚未核实/);
  x.run('clearTime()');assert.equal(x.run('selectedTime()'),null);
});
test('invalid and impossible times are rejected before submission',()=>{
  const x=context();x.el('#pm-earliest').value='2099-01-02T09:00';x.el('#pm-deadline').value='2099-01-02T08:00';assert.throws(()=>x.run('selectedTime()'),/必须早于/);
  x.el('#pm-earliest').value='';x.el('#pm-deadline').value='2000-01-01T08:00';assert.throws(()=>x.run('selectedTime()'),/必须在未来/);
  x.el('#pm-deadline').value='invalid';assert.throws(()=>x.run('selectedTime()'),/时间无效/);
});
test('timed read-only messages go through review while ordinary read-only messages retain the direct path',()=>{
  const body=between(js,"$('#composer').onsubmit=e=>{",'input.oninput=');
  assert.match(body,/action\.access==='read'&&!action\.time\)send\(action\)/);
  assert.match(body,/else review\(null,action/);
  assert.match(cards,/content\.push\(\.\.\.timeFacts\(task\.time\)\)/);
});

test('fall-back repeated local time shows the browser-selected offset and warns before confirmation',()=>{
  const previous=process.env.TZ;
  try{
    process.env.TZ='America/New_York';
    const x=context();x.el('#pm-earliest').value='2027-11-07T01:30';
    const time=x.run('selectedTime()');
    assert.equal(time.earliestStart,Date.parse('2027-11-07T05:30:00Z'));
    assert.notEqual(time.earliestStart,Date.parse('2027-11-07T06:30:00Z'));
    const facts=x.run('timeFacts(selectedTime())').join(' ');
    assert.match(facts,/GMT-04:00/);assert.match(facts,/浏览器默认选择/);assert.match(facts,/核对上方 UTC 偏移/);
  }finally{if(previous===undefined)delete process.env.TZ;else process.env.TZ=previous;}
});

test('unformattable or missing time zones are explicitly unverifiable',()=>{
  const x=context();
  for(const zone of ['Not/A_Real_Zone','']){
    x.c.testTime={earliestStart:Date.UTC(2099,0,2),deadline:null,timezone:zone};
    const facts=x.run('timeFacts(testTime)').join(' ');
    assert.match(facts,/无法在此浏览器核对/);assert.doesNotMatch(facts,/2099-01-02T/);assert.equal(x.run('timeVerifiable(testTime)'),false);
  }
});
