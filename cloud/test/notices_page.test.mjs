import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {test} from 'node:test';
import vm from 'node:vm';

class Element {
  constructor(tag='div', text='', ownerDocument=null) {
    this.ownerDocument=ownerDocument;
    this.tagName=tag.toUpperCase();
    this.textContent=text;
    this.children=[];
    this.hidden=false;
    this.value='';
    this.elements={start:{value:''},end:{value:''},mode:{value:''},offset:{value:''},timezone:{value:''},address:{value:''},enabled:{checked:false}};
    this.attributes={};
  }
  append(...nodes) {
    this.children.push(...nodes);
    for (const node of nodes) if (node instanceof Element) node.parent=this;
  }
  replaceChildren(...nodes) {
    for (const child of this.children) if (child instanceof Element) child.parent=null;
    this.children=[...nodes];
    for (const child of nodes) if (child instanceof Element) child.parent=this;
  }
  contains(node) { return node===this || this.children.some(child=>child instanceof Element&&child.contains(node)); }
  setAttribute(name,value) { this.attributes[name]=value; }
  focus() { this.focused=true; if (this.ownerDocument) this.ownerDocument.activeElement=this; }
  replaceWith(node) {
    const index=this.parent?.children.indexOf(this) ?? -1;
    if (index>=0) this.parent.children[index]=node;
    node.parent=this.parent;
    this.parent=null;
  }
  reset() {}
  set onclick(value) { this._onclick=value; }
  get onclick() { return this._onclick; }
  set onchange(value) { this._onchange=value; }
  get onchange() { return this._onchange; }
  set onsubmit(value) { this._onsubmit=value; }
  get onsubmit() { return this._onsubmit; }
}

function linkParents(node) {
  if (node instanceof Element) for (const child of node.children) {
    if (child instanceof Element) { child.parent=node; linkParents(child); }
  }
}
function descendants(node) {
  return node.children.flatMap(child=>child instanceof Element ? [child,...descendants(child)] : []);
}
const response=(payload,status=200)=>({status,ok:status>=200&&status<300,json:async()=>payload});
const notice=(id,readAt=null,kind='task_progress')=>({id,readAt,kind,at:'2026-12-29T00:00:00Z'});

async function page(fetcher) {
  const elements=new Map();
  const document={
    getElementById(id) {
      if (!elements.has(id)) elements.set(id,new Element(id==='notice-items'?'ul':'div', '', document));
      return elements.get(id);
    },
    createElement(tag) { return new Element(tag,'',document); },
  };
  const storage=new Map();
  const context={
    document,fetch:fetcher,URLSearchParams,Date,JSON,Option:class {constructor(text,value){this.text=text;this.value=value;}},
    location:{hash:'',assign(){}},history:{replaceState(){}},
    sessionStorage:{getItem:key=>storage.get(key)??null,setItem:(key,value)=>storage.set(key,value),removeItem:key=>storage.delete(key)},
    setTimeout,clearTimeout,
  };
  const source=await readFile(new URL('../web/notices.js',import.meta.url),'utf8');
  const boot=vm.runInNewContext(`(async()=>{${source}\n})()`,context);
  await boot;
  for (const element of elements.values()) linkParents(element);
  const get=id=>document.getElementById(id);
  const buttons=node=>descendants(node).filter(child=>child.tagName==='BUTTON');
  const click=async element=>{
    assert.equal(typeof element.onclick,'function');
    element.focus();
    await element.onclick({preventDefault(){},currentTarget:element});
  };
  return {get,buttons,click};
}
const settings=response({mailEnabled:false,categories:[],preferences:[],quiet:null,emails:[],delivery:[]});

test('mark-read mutates only its row; loaded second page, filter, cursor and focus stay intact',async()=>{
  const calls=[];
  const ui=await page(async(url,options={})=>{
    calls.push([String(url),options]);
    if (String(url).endsWith('/settings')) return settings;
    if (options.method==='POST') return response(null,204);
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('before')==='second') return response({items:[notice(1)],before:null});
    if (query.get('before')==='first') return response({items:Array.from({length:50},(_,index)=>notice(51-index,null,51-index===32?'billing_due':'task_progress')),before:'second'});
    return response({items:Array.from({length:50},(_,index)=>notice(101-index)),before:'first'});
  });
  ui.get('notice-category').value='action';
  await ui.click(ui.get('notice-more'));
  const before=ui.get('notice-items').children;
  assert.equal(before.length,100);
  assert.equal(new URL(calls.at(-1)[0],'https://local.invalid').searchParams.get('category'),'action');
  const target=before.find(row=>row.children.some(child=>child?.textContent==='有账单需要处理'));
  assert.ok(target);
  const control=ui.buttons(target)[0];
  await ui.click(control);
  assert.equal(ui.get('notice-items').children.length,100);
  assert.ok(target.children.some(child=>child?.textContent==='已读'&&child.focused));
  assert.equal(ui.buttons(target).length,0);
  const readCall=calls.find(([url,options])=>options.method==='POST'&&String(url).endsWith('/read'));
  assert.ok(readCall);
  assert.deepEqual(JSON.parse(readCall[1].body),{id:32});
  const readPosts=calls.filter(([url,options])=>options.method==='POST'&&String(url).endsWith('/read'));
  const link=target.children.find(child=>child?.tagName==='A');
  link.onclick({preventDefault(){throw new Error('locally read link should navigate normally');}});
  assert.equal(readPosts.length,1);
  assert.equal(calls.filter(([url])=>String(url).includes('/api/notices?')).length,2);
  assert.equal(ui.get('notice-more').hidden,false);
  await ui.click(ui.get('notice-more'));
  assert.equal(ui.get('notice-items').children.length,101);
  assert.equal(new URL(calls.at(-1)[0],'https://local.invalid').searchParams.get('before'),'second');
  assert.equal(new URL(calls.at(-1)[0],'https://local.invalid').searchParams.get('category'),'action');
});

test('failed read preserves the same row and retry control without reloading',async()=>{
  let rejectRead=true;
  const calls=[];
  const ui=await page(async(url,options={})=>{
    calls.push([String(url),options]);
    if (String(url).endsWith('/settings')) return settings;
    if (options.method==='POST') return rejectRead?response({error:'temporary'},500):response(null,204);
    return response({items:[notice(32)],before:'next'});
  });
  const row=ui.get('notice-items').children[0];
  const retry=ui.buttons(row)[0];
  await ui.click(retry);
  assert.equal(ui.get('notice-items').children[0],row);
  assert.equal(ui.buttons(row)[0],retry);
  assert.match(ui.get('notice-status').textContent,/操作未完成/);
  rejectRead=false;
  await ui.click(retry);
  assert.equal(ui.get('notice-items').children[0],row);
  assert.equal(ui.buttons(row).length,0);
  assert.equal(calls.filter(([url])=>String(url).includes('/api/notices?')).length,1);
});

test('a late response from an old filter cannot replace the current category',async()=>{
  const pending=new Map();
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    const query=new URL(String(url),'https://local.invalid').searchParams;
    const category=query.get('category')??'';
    if (!category) return response({items:[notice(1)],before:null});
    return await new Promise(resolve=>pending.set(category,resolve));
  });
  const select=ui.get('notice-category');
  select.value='billing';
  const older=select.onchange({preventDefault(){}});
  select.value='security';
  const newer=select.onchange({preventDefault(){}});
  pending.get('security')(response({items:[notice(3)],before:null}));
  await newer;
  pending.get('billing')(response({items:[notice(2)],before:null}));
  await older;
  const ids=ui.get('notice-items').children.map(row=>row.children[0].textContent);
  assert.deepEqual(ids,['有任务进展']);
  assert.equal(ui.get('notice-items').children.length,1);
});

test('duplicate concurrent page-more clicks send one request and failed paging keeps prior rows',async()=>{
  let finishPage;
  let failPage=true;
  let pageCalls=0;
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('before')==='first') {
      pageCalls++;
      if (failPage) return response({error:'temporary'},500);
      return await new Promise(resolve=>{finishPage=resolve;});
    }
    return response({items:[notice(101),notice(100)],before:'first'});
  });
  const rows=ui.get('notice-items').children;
  await ui.click(ui.get('notice-more'));
  assert.equal(ui.get('notice-items').children.length,2);
  assert.equal(ui.get('notice-more').hidden,false);
  assert.match(ui.get('notice-status').textContent,/操作未完成/);
  failPage=false;
  const first=ui.get('notice-more').onclick({preventDefault(){}});
  const duplicate=ui.get('notice-more').onclick({preventDefault(){}});
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(pageCalls,2);
  finishPage(response({items:[notice(99)],before:null}));
  await Promise.all([first,duplicate]);
  assert.equal(ui.get('notice-items').children.length,3);
  assert.equal(ui.get('notice-items').children[0],rows[0]);
  assert.equal(ui.get('notice-more').hidden,true);
});

test('a failed filter request keeps loaded rows and restores their committed filter',async()=>{
  let failFilter=false;
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('category')==='billing'&&failFilter) return response({error:'temporary'},500);
    return response({items:[notice(query.get('category')==='billing'?2:1)],before:'cursor'});
  });
  const select=ui.get('notice-category');
  const row=ui.get('notice-items').children[0];
  failFilter=true;
  select.value='billing';
  await select.onchange({preventDefault(){}});
  assert.equal(select.value,'');
  assert.equal(ui.get('notice-items').children[0],row);
  assert.equal(ui.get('notice-more').hidden,false);
});

test('pending filter blocks pagination until failure restores its committed cursor',async()=>{
  let rejectFilter;
  const calls=[];
  const ui=await page(async(url,options={})=>{
    calls.push([String(url),options]);
    if (String(url).endsWith('/settings')) return settings;
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('category')==='billing') return await new Promise(resolve=>{rejectFilter=resolve;});
    if (query.has('before')) return response({items:[notice(2)],before:null});
    return response({items:[notice(1)],before:'committed-cursor'});
  });
  const select=ui.get('notice-category');
  select.value='billing';
  const filtering=select.onchange({preventDefault(){}});
  await new Promise(resolve=>setImmediate(resolve));
  await ui.click(ui.get('notice-more'));
  assert.equal(calls.filter(([url])=>new URL(url,'https://local.invalid').searchParams.has('before')).length,0);
  rejectFilter(response({error:'temporary'},500));
  await filtering;
  assert.equal(select.value,'');
  await ui.click(ui.get('notice-more'));
  const pageRequest=calls.at(-1);
  assert.equal(new URL(pageRequest[0],'https://local.invalid').searchParams.get('before'),'committed-cursor');
  assert.equal(new URL(pageRequest[0],'https://local.invalid').searchParams.get('category'),null);
});

test('late pre-read list response preserves the read state when it arrives before POST',async()=>{
  let finishFilter;
  let finishRead;
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    if (options.method==='POST') return await new Promise(resolve=>{finishRead=resolve;});
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('category')==='billing') return await new Promise(resolve=>{finishFilter=resolve;});
    return response({items:[notice(32)],before:'cursor'});
  });
  const oldRow=ui.get('notice-items').children[0];
  const marking=ui.click(ui.buttons(oldRow)[0]);
  await new Promise(resolve=>setImmediate(resolve));
  const select=ui.get('notice-category');
  select.value='billing';
  const filtering=select.onchange({preventDefault(){}});
  await new Promise(resolve=>setImmediate(resolve));
  finishFilter(response({items:[notice(32)],before:'next'}));
  await filtering;
  const currentRow=ui.get('notice-items').children[0];
  assert.notEqual(currentRow,oldRow);
  finishRead(response(null,204));
  await marking;
  assert.equal(ui.buttons(currentRow).length,0);
  const badge=currentRow.children.find(child=>child?.textContent==='已读');
  assert.ok(badge?.focused);
});

test('read completed before a stale list response remains read and regains focus',async()=>{
  let finishFilter;
  let finishRead;
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    if (options.method==='POST') return await new Promise(resolve=>{finishRead=resolve;});
    const query=new URL(String(url),'https://local.invalid').searchParams;
    if (query.get('category')==='billing') return await new Promise(resolve=>{finishFilter=resolve;});
    return response({items:[notice(32)],before:'cursor'});
  });
  const row=ui.get('notice-items').children[0];
  const marking=ui.click(ui.buttons(row)[0]);
  await new Promise(resolve=>setImmediate(resolve));
  const select=ui.get('notice-category');
  select.value='billing';
  const filtering=select.onchange({preventDefault(){}});
  await new Promise(resolve=>setImmediate(resolve));
  finishRead(response(null,204));
  await marking;
  const preRefreshBadge=row.children.find(child=>child?.textContent==='已读');
  assert.ok(preRefreshBadge?.focused);
  finishFilter(response({items:[notice(32)],before:'next'}));
  await filtering;
  const currentRow=ui.get('notice-items').children[0];
  assert.notEqual(currentRow,row);
  assert.equal(ui.buttons(currentRow).length,0);
  const badge=currentRow.children.find(child=>child?.textContent==='已读');
  assert.ok(badge?.focused);
});


test('a delayed read response does not steal focus after the user moves to another row',async()=>{
  let finishRead;
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings')) return settings;
    if (options.method==='POST') return await new Promise(resolve=>{finishRead=resolve;});
    return response({items:[notice(32),notice(33)],before:'cursor'});
  });
  const [row,otherRow]=ui.get('notice-items').children;
  const marking=ui.click(ui.buttons(row)[0]);
  await new Promise(resolve=>setImmediate(resolve));
  const otherControl=ui.buttons(otherRow)[0];
  otherControl.focus();
  finishRead(response(null,204));
  await marking;
  assert.equal(ui.buttons(row).length,0);
  const badge=row.children.find(child=>child?.textContent==='已读');
  assert.ok(badge);
  assert.equal(badge.focused,undefined);
  assert.equal(otherControl.ownerDocument.activeElement,otherControl);
});

test('quiet editor preserves saved zone and reports invalid zone without submitting',async()=>{
  const writes=[];
  const data={mailEnabled:false,categories:[],preferences:[],quiet:{start:1320,end:480,offset:-240,
    timezone:'America/New_York',nextStart:1793500000000,nextEnd:1793538000000},emails:[],delivery:[]};
  const ui=await page(async(url,options={})=>{
    if(options.method==='PUT'){writes.push(JSON.parse(options.body));return response(null,204);}
    if(String(url).endsWith('/settings'))return response(data);
    return response({items:[],before:null});
  });
  const form=ui.get('notice-quiet');
  assert.equal(form.elements.mode.value,'local');
  assert.equal(form.elements.timezone.value,'America/New_York');
  assert.match(ui.get('notice-quiet-next').textContent,/America\/New_York/);
  form.elements.timezone.value='not/a-zone';
  await form.onsubmit({preventDefault(){}});
  assert.equal(writes.length,0);
  assert.match(ui.get('notice-status').textContent,/无法识别/);
  form.elements.timezone.value='America/New_York';
  await form.onsubmit({preventDefault(){}});
  assert.equal(writes[0].timezone,'America/New_York');
  assert.equal(writes[0].mode,'local');
});

test('progress unread email choice is loaded and saved independently',async()=>{
  const requests=[];
  const ui=await page(async(url,options={})=>{
    if (String(url).endsWith('/settings') && options.method==='PUT') {
      requests.push(JSON.parse(options.body));
      return response(null,204);
    }
    if (String(url).endsWith('/settings')) return response({mailEnabled:true,categories:[],preferences:[],quiet:null,emails:[],delivery:[{category:'progress',channel:'email',result:'already_read',at:1}],unreadProgressEmail:true});
    return response({items:[],before:null});
  });
  assert.match(ui.get('notice-delivery').children[0].textContent,/已读，无需发送/);
  const form=ui.get('notice-unread');
  assert.equal(form.elements.enabled.checked,true);
  form.elements.enabled.checked=false;
  await form.onsubmit({preventDefault(){}});
  assert.deepEqual(requests,[{unread_progress_email:false}]);
});
