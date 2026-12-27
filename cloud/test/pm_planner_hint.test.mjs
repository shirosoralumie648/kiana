import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const script=readFileSync(new URL('../web/pm-planner-hint.js',import.meta.url),'utf8');

class Element{
  constructor(id){this.id=id;this.hidden=false;this.listeners=new Map();}
  addEventListener(type,fn){
    if(!this.listeners.has(type))this.listeners.set(type,[]);
    this.listeners.get(type).push(fn);
  }
  dispatch(type,event={}){for(const fn of this.listeners.get(type)??[])fn(event);}
  click(){this.dispatch('click',{preventDefault(){}});}
}

function sandbox({failWrites=false}={}){
  const ids=['pm-planner-hint','pm-planner-hint-save','pm-planner-hint-settings','pm-planner-hint-models','pm-planner-hint-dismiss','composer','settings'];
  const elements=Object.fromEntries(ids.map(id=>[id,new Element(id)]));
  elements['pm-planner-hint'].hidden=true;
  elements['pm-planner-hint-save'].hidden=true;
  const clicks={settings:0};
  elements.settings.addEventListener('click',()=>{clicks.settings++;});
  const store=new Map();
  const document={getElementById:id=>elements[id]??null};
  const window={};
  const context=vm.createContext({
    document,
    window,
    localStorage:{
      getItem:k=>store.get(k)??null,
      setItem:(k,v)=>{
        if(failWrites)throw new Error('QuotaExceededError');
        store.set(k,String(v));
      },
    },
  });
  vm.runInContext(script,context);
  return {context,elements,window,store,clicks};
}

test('hint shows before the first dispatch only when no planner is in effect',()=>{
  const {window,elements}=sandbox();
  const hint=elements['pm-planner-hint'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  assert.equal(hint.hidden,false);
  window.pmPlannerHint.sync({plannerAvailable:true,conversation:[]},'alice');
  assert.equal(hint.hidden,true);
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  assert.equal(hint.hidden,false);
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[{role:'user',text:'hi'}]},'alice');
  assert.equal(hint.hidden,true);
  window.pmPlannerHint.sync({conversation:[]},'alice');
  assert.equal(hint.hidden,true);
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'');
  assert.equal(hint.hidden,true);
});

test('dismissing remembers per account and other accounts still see the hint',()=>{
  const {window,elements,store}=sandbox();
  const hint=elements['pm-planner-hint'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  elements['pm-planner-hint-dismiss'].click();
  assert.equal(hint.hidden,true);
  assert.equal(store.get('pm-planner-hint:alice'),'1');
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  assert.equal(hint.hidden,true);
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'bob');
  assert.equal(hint.hidden,false);
});

test('a failed localStorage write keeps the hint and shows a note',()=>{
  const {window,elements}=sandbox({failWrites:true});
  const hint=elements['pm-planner-hint'];
  const note=elements['pm-planner-hint-save'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  assert.equal(hint.hidden,false);
  elements['pm-planner-hint-dismiss'].click();
  assert.equal(hint.hidden,false);
  assert.equal(note.hidden,false);
});

test('the settings button opens the planner settings; submitting the composer dismisses the hint',()=>{
  const {window,elements,clicks}=sandbox();
  const hint=elements['pm-planner-hint'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  elements['pm-planner-hint-settings'].click();
  assert.equal(clicks.settings,1);
  assert.equal(hint.hidden,true);
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'bob');
  assert.equal(hint.hidden,false);
  elements.composer.dispatch('submit');
  assert.equal(hint.hidden,true);
});

test('a blank composer submission does not dismiss the hint',()=>{
  const {window,elements}=sandbox();
  const hint=elements['pm-planner-hint'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  elements.composer.dispatch('submit',{target:{querySelector:()=>({value:'   '})}});
  assert.equal(hint.hidden,false);
  elements.composer.dispatch('submit',{target:{querySelector:()=>({value:'hi'})}});
  assert.equal(hint.hidden,true);
});

test('the catalog link also dismisses the hint',()=>{
  const {window,elements}=sandbox();
  const hint=elements['pm-planner-hint'];
  window.pmPlannerHint.sync({plannerAvailable:false,conversation:[]},'alice');
  elements['pm-planner-hint-models'].click();
  assert.equal(hint.hidden,true);
});

test('the mode line follows the effective planner, including a deployment default',()=>{
  const {window}=sandbox();
  const text=(zh,en)=>zh;
  assert.equal(window.pmPlannerHint.modeText({plannerAvailable:true,effectiveModel:'deployed',preferences:{model:null}},text),'管家 · deployed');
  assert.equal(window.pmPlannerHint.modeText({plannerAvailable:true,effectiveModel:'custom',preferences:{model:'custom'}},text),'管家 · custom');
  assert.equal(window.pmPlannerHint.modeText({plannerAvailable:false,effectiveModel:null,preferences:{model:null}},text),'任务由你授权的设备执行');
  assert.equal(window.pmPlannerHint.modeText({plannerAvailable:false,effectiveModel:null,preferences:{model:'gone'}},text),'任务由你授权的设备执行');
  assert.equal(window.pmPlannerHint.modeText({preferences:{model:'legacy'}},text),'管家 · legacy');
  assert.equal(window.pmPlannerHint.modeText({preferences:{model:null}},text),'任务由你授权的设备执行');
});

test('the settings dialog has an explicit control to turn planning off',()=>{
  const html=readFileSync(new URL('../web/pm.html',import.meta.url),'utf8');
  const js=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
  const hint=readFileSync(new URL('../web/pm-planner-hint.js',import.meta.url),'utf8');
  assert.match(html,/id="planner-off"/);
  assert.match(js,/\$\('#planner-off'\)\.onclick/);
  assert.match(js,/type:'model',model:null/);
  assert.match(hint,/plannerAvailable===true&&snapshot\.effectiveModel/);
});
