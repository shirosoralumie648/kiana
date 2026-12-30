// Exercise the production PM route, first-snapshot hook and settings button
// with a small DOM. No browser session, account service or network is used.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const pm=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
const pageHtml=readFileSync(new URL('../web/pm.html',import.meta.url),'utf8');
const cards=readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8');
const reminders=readFileSync(new URL('../web/pm-reminders.js',import.meta.url),'utf8');
const sw=readFileSync(new URL('../web/pm-sw.js',import.meta.url),'utf8');

function snippet(source,start,end){
  const from=source.indexOf(start),to=source.indexOf(end,from);
  assert.ok(from>=0&&to>from,`production source contains ${start}`);
  return source.slice(from,to);
}

function createPage(hash,loggedIn=true,oldRoute=false){
  const elements=new Map(),listeners={};
  const calls={opened:0,pushSettings:0,tabs:[],closed:0,focused:0,scrolled:0,focusTarget:'',scrollTarget:'',reminderReads:0};
  const $=selector=>{
    if(elements.has(selector))return elements.get(selector);
    const el={hidden:false,value:'',textContent:'',disabled:selector==='#notify',
      replaceChildren(){},classList:{toggle(){}},
      showModal(){this.open=true;calls.opened++;},
      close(){if(this.open){this.open=false;calls.closed++;}},
      focus(){
        if(!this.disabled&&(selector!=='#push-state'||/id="push-state"[^>]*tabindex="-1"/u.test(pageHtml))){
          calls.focused++;calls.focusTarget=selector;
        }
      },
      scrollIntoView(){calls.scrolled++;calls.scrollTarget=selector;},
      add(){},append(){}};
    elements.set(selector,el);
    return el;
  };
  const context=vm.createContext({
    $,window:{pmPlannerHint:null,addEventListener:(name,fn)=>{listeners[name]=fn;}},
    document:{dispatchEvent(){},addEventListener(){},hidden:false},location:{hash},mobile:{matches:false},
    navigator:{serviceWorker:{addEventListener:(name,fn)=>{listeners['serviceWorker:'+name]=fn;}}},
    pmText:(zh)=>zh,view:null,account:loggedIn?'account-1':'',deadline:Number.MAX_SAFE_INTEGER,
    ready:false,delivery:null,pending:null,tab:'active',mobileTab:'chat',
    setupComposer(){},renderChat(){},renderCards(){calls.tabs.push('render');},watch(){},controls(){},
    connection(){},handledCount(){return 0;},currentTask(){return true;},
    passkeyAvailable:async()=>true,graceMinutes:()=>0,pushSettings(){calls.pushSettings++;},
    accountHeaders:()=>({'X-Kiana-Account':'account-1'}),approvalQueue:()=>[],
    fetch:async url=>{if(url==='/api/pm/reminders')calls.reminderReads++;return {ok:true,json:async()=>({models:[],reminders:[]})};},
    AbortSignal,
    preferenceList(el,labels,current,fallback){el.replaceChildren();el.value=current||fallback;},
    Option:class {constructor(label,value){this.label=label;this.value=value;}},
    Date,JSON,Object,Number,Promise,clearTimeout(){},setTimeout(){return 0;},
    CustomEvent:class {},
  });
  const routing=oldRoute
    ?snippet(pm,'function usable()','function openLink()')+
      "function openLink(){if(view&&location.hash)showTab(location.hash.slice(1));}"
    :snippet(pm,'function usable()','function accountHeaders()');
  const program=[
    'let settingsRoute=false;',
    reminders,
    cards.split('\n').find(line=>line.startsWith('const tabs=')),
    routing,
    snippet(pm,'function retain(next){','async function refresh('),
    "window.addEventListener('hashchange',openLink);",
    snippet(pm,"if('serviceWorker' in navigator){",'function draftReviewNotice()'),
    snippet(pm,'function preferenceList(','for(const [selector,field,type]')
  ].join('\n');
  vm.runInContext(program,context);
  const snapshot={revision:1,devices:[],tickets:[],conversation:[],preferences:{project:null,model:null,autoRead:false}};
  context.snapshot=snapshot;
  return {
    context,calls,elements,listeners,snapshot,
    retain(){vm.runInContext('retain(snapshot)',context);},
    setLoggedIn(value){context.account=value?'account-1':'';},
    navigate(next){context.location.hash=next;listeners.hashchange();},
    message(data){
      const before=context.location.hash;
      listeners['serviceWorker:message']({data});
      if(before!==context.location.hash)listeners.hashchange();
    },
    async settle(){await new Promise(resolve=>setImmediate(resolve));}
  };
}

function createWorker(pages=[]){
  const listeners={},opened=[],focused=[];
  const context=vm.createContext({URL,URLSearchParams,
    self:{location:{origin:'https://kiana.example'},
      addEventListener:(name,fn)=>{listeners[name]=fn;},
      clients:{
        matchAll:async()=>pages,
        openWindow:async url=>{opened.push(url);}
      }}
  });
  vm.runInContext(sw,context,{filename:'pm-sw.js'});
  return {opened,focused,async click(data){
    let done;
    listeners.notificationclick({notification:{data,close(){}},waitUntil:promise=>{done=promise;}});
    await done;
  }};
}

test('首次数据载入及 hashchange 会打开通知设置一次',async()=>{
  assert.ok(pageHtml.indexOf('<script defer src="/pm-reminders.js">') >= 0);
  assert.ok(pageHtml.indexOf('<script defer src="/pm-reminders.js">') < pageHtml.indexOf('<script defer src="/pm.js">'));
  assert.match(pageHtml,/id="notify"[^>]* disabled/u);
  assert.match(pageHtml,/id="push-state" role="status" tabindex="-1"/u);
  const cold=createPage('#settings');
  cold.retain();
  await cold.settle();
  assert.equal(cold.elements.get('#preferences').open,true);
  assert.equal(cold.calls.opened,1);
  assert.equal(cold.calls.reminderReads,2);
  assert.equal(cold.calls.pushSettings,1);
  assert.equal(cold.calls.focused,1);
  assert.equal(cold.calls.scrolled,1);
  assert.equal(cold.calls.focusTarget,'#push-state');
  assert.equal(cold.calls.scrollTarget,'#push-state');
  cold.navigate('#settings');
  await cold.settle();
  assert.equal(cold.calls.opened,1);
  assert.equal(cold.calls.pushSettings,1);
  assert.equal(cold.calls.focused,2);
  assert.equal(cold.calls.scrolled,2);
});

test('登录过期时不打开；登录后的首次快照再打开设置',async()=>{
  const page=createPage('#settings',false);
  page.retain();
  await page.settle();
  assert.equal(page.calls.opened,0);
  page.setLoggedIn(true);
  vm.runInContext('view=null; retain(snapshot)',page.context);
  await page.settle();
  assert.equal(page.calls.opened,1);
  assert.equal(page.calls.pushSettings,1);
  assert.equal(page.calls.focused,1);
});

test('从设置导航回工单页会关闭路由打开的设置并保留正常页签',async()=>{
  const page=createPage('#settings');
  page.retain();
  await page.settle();
  page.navigate('#needs');
  assert.equal(page.elements.get('#preferences').open,false);
  assert.equal(page.calls.closed,1);
  assert.equal(page.context.mobileTab,'needs');
  assert.equal(page.calls.tabs.length,2);
  assert.equal(page.calls.pushSettings,1);
});

test('用户手动点设置按钮仍只走原设置入口',async()=>{
  const page=createPage('');
  page.retain();
  await page.settle();
  await vm.runInContext("$('#settings').onclick()",page.context);
  assert.equal(page.calls.opened,1);
  assert.equal(page.calls.pushSettings,1);
  assert.equal(page.calls.focused,0);
  assert.equal(page.calls.scrolled,0);
});

test('实际 Service Worker 通知点击经现有窗口和路由打开设置',async()=>{
  const page=createPage('#needs');
  page.retain();
  const client={url:'https://kiana.example/pm#needs',
    postMessage(message){page.message(message);},
    async focus(){}};
  const worker=createWorker([client]);
  await worker.click({test:true});
  await page.settle();
  assert.equal(page.elements.get('#preferences').open,true);
  assert.equal(page.calls.opened,1);
  assert.equal(page.calls.pushSettings,1);
  assert.equal(page.calls.focused,1);
  assert.deepEqual(worker.opened,[]);

  page.elements.get('#preferences').close();
  await worker.click({test:true});
  await page.settle();
  assert.equal(page.calls.opened,2);
  assert.equal(page.calls.pushSettings,2);
  assert.equal(page.calls.focused,2);

  await worker.click({test:true});
  await page.settle();
  assert.equal(page.calls.opened,2);
  assert.equal(page.calls.pushSettings,2);
  assert.equal(page.calls.focused,3);

  const cold=createWorker();
  await cold.click({test:true});
  assert.deepEqual(cold.opened,['/pm#settings']);
  const loaded=createPage(new URL(cold.opened[0],'https://kiana.example').hash);
  loaded.retain();
  await loaded.settle();
  assert.equal(loaded.calls.opened,1);
  assert.equal(loaded.calls.pushSettings,1);
  assert.equal(loaded.calls.focused,1);
});

test('旧版页签路由反例：设置 hash 会被忽略，设置处理器没有运行',async()=>{
  const old=createPage('#settings',true,true);
  old.retain();
  await old.settle();
  assert.equal(old.calls.opened,0);
  assert.equal(old.calls.pushSettings,0);
});
