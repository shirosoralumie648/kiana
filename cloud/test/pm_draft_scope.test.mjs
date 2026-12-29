import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const conversation=readFileSync(new URL('../web/pm-conversation.js',import.meta.url),'utf8');
const pm=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
const between=(s,a,b)=>s.slice(s.indexOf(a),s.indexOf(b));
function page(storage,devices){
  const elements=new Map();
  const element=id=>{
    if(!elements.has(id))elements.set(id,{value:'',hidden:false,checked:false,textContent:'',children:[],replaceChildren(...items){this.children=items;this.value=items[0]?.value||'';},add(item){this.children.push(item);if(item.selected)this.value=item.value;},showModal(){},focus(){}});
    return elements.get(id);
  };
  const context=vm.createContext({
    sessionStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,String(v)),removeItem:k=>storage.delete(k)},
    document:{getElementById:element},$:s=>element(s.replace('#','')),
    Option:function(text,value,defaultSelected=false,selected=false){return {text,value,selected};},
    pmText:zh=>zh,rights:()=> '只读',usable:()=>true,warn:()=>{},controls:()=>{},updateProjectControls:()=>{},TextEncoder,
    input:element('input'),view:{devices},busy:false,ready:true,
  });
  vm.runInContext(`const fresh=()=>({access:'read',network:false,acceptanceCriteria:[]});let options=fresh();let draftOwner='';const draftMode='kiana.pm.draft.enabled';const draftKey=()=> 'kiana.pm.draft.'+draftOwner;const draftScopeKey=()=>draftKey()+'.scope';const draftPendingKey=()=>draftKey()+'.pending';let draftReview=null,draftPending=false;function draftPendingNotice(){document.getElementById('pm-draft-pending').hidden=!draftPending;}`,context);
  vm.runInContext(between(pm,"let timeDraftZone=","$('#composer').onsubmit="),context);
  vm.runInContext(between(conversation,'function draftEnabled()','function clearConversationMemory()'),context);
  vm.runInContext(between(pm,'function draftReviewNotice()','function preferenceList('),context);
  return {context,element,run:source=>vm.runInContext(source,context)};
}
const devices=[{id:'one',name:'One',online:true,ceiling:{projects:['gallery']}},{id:'two',name:'Two',online:true,ceiling:{projects:['catalog']}},{id:'three',name:'Three',online:true,ceiling:{projects:['catalog']}}];
test('unavailable session storage leaves the unconfirmed request in memory only',()=>{
  const context=vm.createContext({sessionStorage:{getItem(){throw Error('blocked');},setItem(){throw Error('blocked');}},document:{getElementById:()=>({hidden:false})}});
  vm.runInContext(between(conversation,"let draftOwner=''",'const phase='),context);
  vm.runInContext(between(conversation,'function draftEnabled()','function saveDraft()'),context);
  vm.runInContext("draftOwner='alice';markDraftPending(true,{version:1,id:'one',key:'{}'})",context);
  assert.equal(vm.runInContext('draftPending && pendingRetry.id',context),'one');
});
test('scope and criteria survive a reload and require review without restoring rights',()=>{
  const storage=new Map();const a=page(storage,devices);a.run("setupComposer('alice'); input.value='检查 README'; options={project:'catalog',device:'two',access:'execute',network:true,acceptanceCriteria:['file:proof.txt exists']};saveDraft()");
  const b=page(storage,devices);b.run("setupComposer('alice')");
  assert.equal(b.run('input.value'),'检查 README');assert.equal(b.run('options.project'),'catalog');assert.equal(b.run('options.device'),'two');assert.equal(b.run('options.access'),'read');assert.equal(b.run('options.network'),false);assert.equal(b.run('options.acceptanceCriteria[0]'),'file:proof.txt exists');assert.equal(b.run('!!draftReview'),true);
  b.run("input.value='检查 README 修改';saveDraft()");const edited=page(storage,devices);edited.run("setupComposer('alice')");assert.equal(edited.run('options.device'),'two');assert.equal(edited.run('options.acceptanceCriteria[0]'),'file:proof.txt exists');
  b.element('scope').onclick();assert.equal(b.element('criteria').value,'file:proof.txt exists');b.element('options').returnValue='ok';b.element('options').onclose();assert.equal(b.run('!!draftReview'),false);
  const c=page(storage,devices);c.run("setupComposer('alice')");assert.equal(c.run('!!draftReview'),true);assert.equal(c.run('options.device'),'two');
  const other=page(storage,devices);other.run("setupComposer('bob')");assert.equal(other.run('input.value'),'');
});
test('time requirements survive draft reload and require time review',()=>{
  const storage=new Map();const a=page(storage,devices);a.run("setupComposer('alice');input.value='明早检查';$('#pm-earliest').value='2099-01-02T08:00';$('#pm-deadline').value='2099-01-03T08:00';saveDraft()");
  const b=page(storage,devices);b.run("setupComposer('alice')");
  assert.equal(b.element('pm-earliest').value,'2099-01-02T08:00');assert.equal(b.element('pm-deadline').value,'2099-01-03T08:00');assert.ok(b.run('selectedTime().timezone'));
  b.run("restoreTimeDraft({start:'2099-01-02T08:00',end:'',timezone:'changed-zone'})");assert.throws(()=>b.run('selectedTime()'),/时区已改变/);
});
test('old drafts require choosing a target; simple automatic drafts do not',()=>{
  const storage=new Map([['kiana.pm.draft.alice','old']]);const old=page(storage,devices);old.run("setupComposer('alice')");assert.equal(old.run('draftReview.legacy'),true);old.element('scope').onclick();old.element('options').returnValue='ok';old.element('options').onclose();assert.equal(old.run('draftReview.legacy'),true);
  old.element('target').value=JSON.stringify({project:'catalog',device:'two'});old.element('options').onclose();assert.equal(old.run('!!draftReview'),false);
  const simple=new Map();const a=page(simple,devices);a.run("setupComposer('alice');input.value='hello';saveDraft()");const b=page(simple,devices);b.run("setupComposer('alice')");assert.equal(b.run('!!draftReview'),false);
});

test('real page reload checks target, criteria, availability and uncertain submission',
  {skip:!process.env.KIANA_PLAYWRIGHT,timeout:30000},async t=>{
  const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await chromium.launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
  t.after(()=>browser.close());
  const page=await browser.newPage({locale:'zh-CN'});
  page.setDefaultTimeout(10000);
  let posted=[], offline=false, failPost=false, unauthorized=false, owner='alice', holdPost=null;
  const snapshot=()=>({revision:1,conversation:[],tickets:[],preferences:{project:'gallery',model:null,autoRead:true},
    devices:devices.map(d=>({...d,online:offline&&d.id==='two'?false:d.online,ceiling:{...d.ceiling,capabilities:['filesystem'],allowWrite:false,allowNetwork:false}}))});
  await page.route('**/*',async route=>{
    const url=new URL(route.request().url());
    if(url.pathname==='/api/auth/logout')return route.fulfill({status:200});
    if(url.pathname==='/api/pm'){
      if(unauthorized)return route.fulfill({status:401});
      if(route.request().method()==='POST'){
        posted.push(route.request().postDataJSON());
        if(holdPost)await holdPost;
        if(failPost)return route.abort('failed');
      }
      return route.fulfill({status:200,contentType:'application/json',headers:{'X-Kiana-Account':owner,'X-Kiana-Expires':String(Date.now()+600000)},body:JSON.stringify(snapshot())});
    }
    const name=url.pathname==='/pm'?'pm.html':url.pathname.slice(1);
    if(!/^[a-z0-9.-]+$/u.test(name))return route.fulfill({status:404});
    try{
      const shared={'pm-kit.js':'desk-kit.js','desk.css':'desk.css'};
      const path=shared[name]?'../../crates/kiana-server/src/daemon/desk/'+shared[name]:'../web/'+name;
      const body=readFileSync(new URL(path,import.meta.url));
      return route.fulfill({status:200,contentType:name.endsWith('.js')?'application/javascript':name.endsWith('.css')?'text/css':'text/html',body});
    }catch{return route.fulfill({status:404});}
  });
  t.diagnostic('open page and set catalog scope');
  const deskCss=page.waitForResponse(response=>new URL(response.url()).pathname==='/desk.css');
  await page.goto('http://localhost/pm');
  assert.equal((await deskCss).status(),200);
  await page.locator('#composer textarea').fill('检查 README');
  await page.locator('#scope').click();
  await page.locator('#target').selectOption(JSON.stringify({project:'catalog',device:'two'}));
  await page.locator('#criteria').fill('file:proof.txt exists');
  await page.locator('#options button[value=ok]').click();
  await page.waitForFunction(()=>document.querySelector('#scope').textContent.includes('catalog'));
  t.diagnostic('reload and review restored scope');
  await page.reload();
  await page.locator('#pm-draft-review').waitFor({state:'visible'});
  await page.locator('#composer').evaluate(el=>el.requestSubmit());
  assert.equal(posted.length,0);
  await page.locator('#scope').click();
  assert.equal(await page.locator('#target').inputValue(),JSON.stringify({project:'catalog',device:'two'}));
  assert.equal(await page.locator('#criteria').inputValue(),'file:proof.txt exists');
  await page.locator('#options button[value=ok]').click();
  t.diagnostic('check offline target');
  offline=true;await page.reload();
  await page.locator('#scope').click();await page.locator('#options button[value=ok]').click();
  await page.locator('#composer').evaluate(el=>el.requestSubmit());assert.equal(posted.length,0);
  t.diagnostic('submit and simulate lost reply');
  offline=false;await page.reload();
  await page.locator('#scope').click();await page.locator('#options button[value=ok]').click();
  failPost=true;let releasePost;holdPost=new Promise(resolve=>{releasePost=resolve;});
  await page.locator('#send').click();
  await page.waitForFunction(()=>document.querySelector('#send').disabled);
  await page.evaluate(()=>refresh());
  assert.equal(await page.locator('#send').isDisabled(),true);
  assert.equal(posted.length,1);
  holdPost=null;releasePost();
  await page.waitForFunction(()=>document.querySelector('#notice').textContent.includes('未收到确认'));
  assert.equal(posted.length,1);assert.equal(posted[0].action.device,'two');assert.deepEqual(posted[0].action.acceptanceCriteria,['file:proof.txt exists']);
  await page.locator('#pm-draft-pending').waitFor({state:'visible'});
  await page.waitForFunction(()=>!document.querySelector('#send').disabled);
  await page.locator('#pm-draft-pending-retry').click();await page.locator('#send').click();
  await page.waitForFunction(()=>!document.querySelector('#send').disabled);
  assert.equal(posted.length,2);assert.deepEqual(posted[1],posted[0]);
  await page.reload();await page.locator('#pm-draft-pending-retry').waitFor({state:'visible'});
  await page.locator('#scope').click();await page.locator('#options button[value=ok]').click();
  await page.locator('#pm-draft-pending-retry').click();await page.locator('#send').click();
  await page.waitForFunction(()=>!document.querySelector('#send').disabled);
  assert.equal(posted.length,3);assert.deepEqual(posted[2],posted[0]);
  await page.locator('#pm-draft-pending-retry').click();
  await page.locator('#composer textarea').fill('改变正文');
  await page.locator('#pm-draft-pending-original summary').click();
  assert.match(await page.locator('#pm-draft-pending-content').textContent(),/检查 README/);
  assert.match(await page.locator('#pm-draft-pending-content').textContent(),/catalog \/ two/);
  await page.locator('#scope').click();await page.locator('#target').selectOption(JSON.stringify({project:'gallery',device:'one'}));await page.locator('#options button[value=ok]').click();
  await page.locator('#composer').evaluate(el=>el.requestSubmit());assert.equal(posted.length,3);
  t.diagnostic('reload unconfirmed submission');
  await page.reload();await page.locator('#pm-draft-pending').waitFor({state:'visible'});
  await page.locator('#composer').evaluate(el=>el.requestSubmit());assert.equal(posted.length,3);
  await page.locator('#pm-draft-pending-continue').click();assert.equal(posted.length,3);
  failPost=false;await page.locator('#composer textarea').fill('检查 README');
  await page.locator('#scope').click();await page.locator('#target').selectOption(JSON.stringify({project:'catalog',device:'two'}));await page.locator('#options button[value=ok]').click();await page.locator('#send').click();
  await page.waitForFunction(()=>document.querySelector('#composer textarea').value==='');
  assert.equal(posted.length,4);assert.notEqual(posted[3].id,posted[0].id);assert.deepEqual(posted[3].action,posted[0].action);
  failPost=true;await page.locator('#composer textarea').fill('私人草稿');await page.locator('#send').click();
  await page.locator('#pm-draft-pending').waitFor({state:'visible'});
  assert.ok(await page.evaluate(()=>sessionStorage.getItem('kiana.pm.draft.alice.pending')));
  await page.locator('#pm-draft').uncheck();
  assert.equal(await page.evaluate(()=>sessionStorage.getItem('kiana.pm.draft.alice.pending')),null);
  await page.locator('#pm-draft').check();
  await page.reload();await page.locator('#pm-draft-pending-retry').waitFor({state:'visible'});
  assert.ok(await page.evaluate(()=>sessionStorage.getItem('kiana.pm.draft.alice.pending')));
  unauthorized=true;await page.evaluate(()=>refresh());await page.locator('#login').waitFor({state:'visible'});
  assert.equal(await page.evaluate(()=>eval('pendingRetry')),null);
  unauthorized=false;owner='bob';await page.evaluate(()=>refresh());
  await page.locator('#composer textarea').waitFor({state:'visible'});
  assert.equal(await page.locator('#composer textarea').inputValue(),'');
  assert.equal(await page.locator('#pm-draft-pending').isHidden(),true);
  unauthorized=true;await page.evaluate(()=>refresh());await page.locator('#login').waitFor({state:'visible'});
  unauthorized=false;owner='alice';await page.evaluate(()=>refresh());
  await page.locator('#pm-draft-pending-retry').waitFor({state:'visible'});
  await page.locator('#settings').click();await page.locator('#logout').click();
  await page.locator('#login').waitFor({state:'visible'});
  assert.equal(await page.evaluate(()=>sessionStorage.getItem('kiana.pm.draft.alice.pending')),null);

});
