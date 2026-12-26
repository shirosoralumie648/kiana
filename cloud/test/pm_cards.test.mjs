import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const deskKit=readFileSync(new URL('../../crates/kiana-server/src/daemon/desk/desk-kit.js',import.meta.url),'utf8');
const cards=readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8');

const matches=(el,selector)=>selector.split(',').some(part=>{
  const attr=/\[([a-z-]+)\]/u.exec(part);
  const tag=part.replace(/\[[^\]]+\]/u,'').trim();
  if(tag&&el.tagName!==tag.toUpperCase())return false;
  if(attr){
    const name=attr[1], value=name.startsWith('data-')
      ? el.dataset[name.slice(5).replace(/-([a-z])/gu,(_,c)=>c.toUpperCase())]
      : el.getAttribute(name);
    if(value===undefined||value===null)return false;
  }
  return true;
});

class Element {
  constructor(tag){
    this.tagName=tag.toUpperCase();
    this.children=[];
    this.parentNode=null;
    this.dataset={};
    this.attrs={};
    this.className='';
    this.textContent='';
    this.value='';
    this.selectionStart=0;
    this.selectionEnd=0;
    this.scrollTop=0;
    this.oninput=null;
    this.classList={
      toggle:(name,force)=>{
        const classes=new Set(this.className.split(/\s+/u).filter(Boolean));
        if(force===undefined?classes.has(name):!force)classes.delete(name);else classes.add(name);
        this.className=[...classes].join(' ');
        return classes.has(name);
      },
    };
  }
  setAttribute(name,value){this.attrs[name]=String(value);}
  getAttribute(name){return Object.hasOwn(this.attrs,name)?this.attrs[name]:null;}
  append(...items){
    for(const item of items){
      if(item==null)continue;
      if(typeof item==='string'){this.textContent+=item;continue;}
      item.parentNode=this;
      this.children.push(item);
    }
  }
  replaceChildren(...items){
    for(const child of this.children)child.parentNode=null;
    this.children=[];
    this.append(...items);
  }
  contains(target){
    for(let node=target;node;node=node.parentNode)if(node===this)return true;
    return false;
  }
  closest(selector){
    for(let node=this;node;node=node.parentNode)if(matches(node,selector))return node;
    return null;
  }
  querySelectorAll(selector){
    const out=[];
    const walk=node=>{
      for(const child of node.children){
        if(matches(child,selector))out.push(child);
        walk(child);
      }
    };
    walk(this);
    return out;
  }
  querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
  focus(){this.ownerDocument.activeElement=this;}
  setSelectionRange(start,end){this.selectionStart=start;this.selectionEnd=end;}
}

function sandbox(view){
  const body=new Element('body');
  const briefs=new Element('div'), count=new Element('span'), rail=new Element('div'), railTitle=new Element('h2'), main=new Element('main');
  body.append(main,rail,briefs);rail.append(railTitle);
  const document={
    activeElement:null,
    documentElement:{lang:'zh-CN'},
    createElement(tag){const el=new Element(tag);el.ownerDocument=document;return el;},
    querySelector(selector){
      if(selector==='#briefs')return briefs;
      if(selector==='#count')return count;
      if(selector==='.rail-head h2')return railTitle;
      if(selector==='main')return main;
      return body.querySelector(selector);
    },
    querySelectorAll(selector){
      return selector==='[data-tab]'?[]:body.querySelectorAll(selector);
    },
  };
  const calls={review:[],warn:[]};
  const context=vm.createContext({
    document,
    mobile:{matches:false},
    mobileTab:'chat',
    tab:'needs',
    view,
    pmText:(zh,en)=>zh,
    pmTicketLink:id=>{const link=document.createElement('a');link.href='/ticket?'+id;return link;},
    review:(...args)=>calls.review.push(args),
    warn:text=>calls.warn.push(text),
  });
  vm.runInContext(deskKit,context);
  vm.runInContext(cards,context);
  return {context,briefs,calls};
}

const ticket=overrides=>({
  taskId:'pm-r-0',project:'gallery',state:'queued',attention:'needs_criteria',
  objective:'写入文件',access:'write',network:false,updatedAt:Date.UTC(2026,0,1),
  approvals:[],acceptanceCriteria:[],criteriaAuto:[],choices:[{device:'dev-1',name:'本机',project:'gallery'}],
  ...overrides,
});
const snapshot=overrides=>{
  const task=ticket(overrides);
  return {
    revision:1,
    conversation:[],
    devices:[{id:'dev-1',name:'本机',online:true,ceiling:{projects:['gallery']}}],
    tickets:[task],
  };
};

test('live card refresh, tab switch and breakpoint preserve typed acceptance criteria',()=>{
  const {context,briefs,calls}=sandbox(snapshot());
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  let area=briefs.querySelectorAll('textarea')[0];
  assert.ok(area,'needs_criteria card renders a criteria textarea');
  assert.equal(area.value,'');
  const typed='file:README.md exists\nfile:README.md non-empty';
  area.value=typed;
  area.selectionStart=area.selectionEnd=typed.length;
  area.focus();
  area.oninput?.();
  // A live update (another ticket or device change) calls renderCards().
  context.view={...snapshot(),revision:2,devices:[...snapshot().devices,{id:'dev-2',name:'另一台',online:true,ceiling:{projects:['gallery']}}]};
  render();
  area=briefs.querySelectorAll('textarea')[0];
  assert.equal(area.value,typed);
  assert.equal(context.document.activeElement,area);
  assert.equal(area.selectionStart,typed.length);
  assert.equal(area.selectionEnd,typed.length);
  // showTab() clears the list before renderCards().
  briefs.replaceChildren();
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,typed);
  // Crossing the mobile breakpoint re-renders the same cards.
  context.mobile={matches:true};
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,typed);
  // The dispatch button reads the preserved value rather than an empty textarea.
  const dispatch=briefs.querySelectorAll('button').find(el=>el.textContent.startsWith('补条件后派给'));
  assert.ok(dispatch);
  dispatch.onclick();
  assert.deepEqual(calls.warn,[]);
  assert.equal(calls.review.length,1);
  const [,action]=calls.review[0];
  assert.equal(action.type,'choose');
  assert.equal(action.taskId,'pm-r-0');
  assert.equal(action.device,'dev-1');
  assert.equal(action.project,'gallery');
  assert.equal(action.confirmed,true);
  assert.deepEqual([...action.acceptanceCriteria],['file:README.md exists','file:README.md non-empty']);
});

test('criteria drafts are discarded when dispatch no longer needs them or the session ends',()=>{
  const {context,briefs}=sandbox(snapshot());
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  let area=briefs.querySelectorAll('textarea')[0];
  area.value='file:README.md exists';
  area.oninput?.();
  // Another client supplies criteria and the ticket leaves needs_criteria.
  context.view=snapshot({attention:'confirm_dispatch'});
  render();
  assert.equal(briefs.querySelectorAll('textarea').length,0);
  // If it returns to needs_criteria, stale input must not resurface.
  context.view=snapshot();
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,'');
  // Logout calls clearCriteriaDrafts(); its draft must not leak to the next account.
  area=briefs.querySelectorAll('textarea')[0];
  area.value='敏感验收条件';
  area.oninput?.();
  vm.runInContext('clearCriteriaDrafts()',context);
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,'');
});
