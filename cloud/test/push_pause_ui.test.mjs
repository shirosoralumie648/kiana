import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../web/pm-push.js',import.meta.url),'utf8');
function setup(replies,confirm=true){
  const nodes=new Map(), requests=[];
  class Node{
    constructor(tag){this.tagName=tag;this.children=[];this.hidden=false;this.value='';}
    append(...children){this.children.push(...children);}
    before(){}
    after(){}
    replaceChildren(...children){this.children=children;}
    setAttribute(name,value){this[name]=value;}
    querySelector(){return null;}
    querySelectorAll(){return [];}
  }
  for(const id of ['push-options','notify','push-state','delivery-frequency','delivery-later'])nodes.set(id,new Node('div'));
  const sandbox={document:{createElement:tag=>new Node(tag),documentElement:{lang:'zh-CN'}},
    navigator:{userAgent:'test'},window:{confirm:()=>confirm},$:(selector)=>nodes.get(selector.slice(1)),
    account:'owner',usable:()=>true,view:{devices:[]},pmText:text=>text,accountHeaders:()=>({}),
    AbortSignal,Date,setTimeout:()=>1,clearTimeout:()=>{},
    fetch:async(_url,settings)=>{requests.push(settings.body?JSON.parse(settings.body):null);return {ok:true,json:async()=>replies.shift()};}};
  vm.createContext(sandbox);vm.runInContext(source,sandbox);
  vm.runInContext("ensureUi(); push={enabled:true,serverEnabled:true,devices:[{name:'演示电脑',current:true}],otherApprovalDevices:0}; renderPush()",sandbox);
  return {sandbox,requests,get:expr=>vm.runInContext(expr,sandbox),run:expr=>vm.runInContext(expr,sandbox)};
}

test('仅暂停当前浏览器，零台设备时确认，提前结束且不处理审批',async()=>{
  const until=Date.now()+3600000;
  const h=setup([{otherApprovalDevices:0},{pauseUntil:until,otherApprovalDevices:0},{pauseUntil:0,otherApprovalDevices:0}]);
  h.get('ui.pauseUntil').value=new Date(until-new Date().getTimezoneOffset()*60000).toISOString().slice(0,16);
  await h.run('setPause(false)');
  assert.deepEqual(Object.keys(h.requests[1]),['pauseUntil']);
  assert.ok(h.requests[1].pauseUntil>Date.now());
  assert.match(h.get('ui.pauseInfo.textContent'),/演示电脑.*暂停至/);
  assert.match(h.get('ui.pauseInfo.textContent'),/不会处理审批或标记已读/);
  await h.run('setPause(true)');
  assert.deepEqual(h.requests[2],{pauseUntil:0});
  assert.match(h.get('ui.pauseInfo.textContent'),/未暂停/);
});

test('取消风险提示或输入过去时间时不提交',async()=>{
  const h=setup([{otherApprovalDevices:0}],false);
  h.get('ui.pauseUntil').value=new Date(Date.now()+3600000-new Date().getTimezoneOffset()*60000).toISOString().slice(0,16);
  await h.run('setPause(false)');
  assert.deepEqual(h.requests,[null]);
  h.get('ui.pauseUntil').value='2000-01-01T12:00';
  await h.run('setPause(false)');
  assert.equal(h.requests.length,1);
  assert.match(h.get('ui.pauseInfo.textContent'),/请选择将来/);
});

test('旧订阅只有用户明确同意才清除',async()=>{
  const cancelled=setup([],false);
  cancelled.run('registration={pushManager:{getSubscription:async()=>null}}; pushSettings=async()=>{}');
  assert.equal(await cancelled.run('clearLegacySubscription()'),false);
  assert.deepEqual(cancelled.requests,[]);
  const accepted=setup([{enabled:false}],true);
  accepted.run('registration={pushManager:{getSubscription:async()=>null}}; pushSettings=async()=>{}');
  assert.equal(await accepted.run('clearLegacySubscription()'),true);
  assert.deepEqual(accepted.requests,[{endpoint:null}]);
});

test('本机订阅失效时修改暂停不虚报已经恢复接收',async()=>{
  const until=Date.now()+3600000;
  const h=setup([{otherApprovalDevices:0},{enabled:true,pauseUntil:until,otherApprovalDevices:0}]);
  h.run('push.enabled=false; push.serverEnabled=true');
  h.get('ui.pauseUntil').value=new Date(until-new Date().getTimezoneOffset()*60000).toISOString().slice(0,16);
  await h.run('setPause(false)');
  assert.equal(h.get('push.enabled'),false);
  assert.equal(h.get('push.serverEnabled'),true);
});

test('本机没有活动订阅时仍可主动撤销账号中的旧设备',async()=>{
  const h=setup([{enabled:false,devices:[]}]);
  h.run('push.enabled=false; push.serverEnabled=false; pushSettings=async()=>{}');
  await h.run("revokeDevice('old-device')");
  assert.deepEqual(h.requests,[{revoke:'old-device'}]);
});

test('活动旧订阅关闭时也必须先确认',async()=>{
  const cancelled=setup([],false);
  cancelled.run('push.legacyRegistered=true; registration={pushManager:{getSubscription:async()=>null}}; pushSettings=async()=>{}');
  await cancelled.run("$('#notify').onclick()");
  assert.deepEqual(cancelled.requests,[]);
  const accepted=setup([{enabled:false}],true);
  accepted.run('push.legacyRegistered=true; registration={pushManager:{getSubscription:async()=>null}}; pushSettings=async()=>{}');
  await accepted.run("$('#notify').onclick()");
  assert.deepEqual(accepted.requests,[{endpoint:null}]);
});

test('通知状态显示最近失败、旧成功和暂停；常用设备与旧会话订阅一致',()=>{
  const h=setup([]);
  const accepted=1767000000000,failed=accepted+60000;
  const acceptedLabel=h.get(`formatTime(${accepted})`);
  const failedLabel=h.get(`formatTime(${failed})`);
  const status=trusted=>{
    h.run(`push={enabled:true,serverEnabled:true,trusted:${trusted},devices:[],otherApprovalDevices:1,
      lastDeliveredAt:${accepted},lastFailureAt:${failed},failureCount:2,pauseUntil:${Date.now()+3600000}}; renderPush()`);
    return h.get('ui.last.textContent');
  };
  const legacy=status(false),device=status(true);
  assert.equal(legacy,device);
  assert.match(legacy,/最近尝试失败/);
  assert.match(legacy,/连续失败 2 次/);
  assert.ok(legacy.includes(acceptedLabel));
  assert.ok(legacy.includes(failedLabel));
  assert.match(h.get('ui.pauseInfo.textContent'),/通知暂停至/);
  assert.match(h.get('ui.pauseInfo.textContent'),/不会处理审批或标记已读/);

  h.run(`push={enabled:true,serverEnabled:true,trusted:false,devices:[],otherApprovalDevices:1,
    lastDeliveredAt:${accepted+300000},lastFailureAt:${failed},failureCount:0,pauseUntil:0}; renderPush()`);
  const recovered=h.get('ui.last.textContent');
  assert.match(recovered,/最近尝试：推送服务接受/);
  assert.match(recovered,/此前失败 .*，已恢复/);
  assert.doesNotMatch(recovered,/连续失败，已通过/);

  h.run(`push={enabled:true,serverEnabled:true,trusted:true,devices:[],otherApprovalDevices:1,
    lastDeliveredAt:${accepted},lastFailureAt:${failed+120000},failureCount:3,pauseUntil:0}; renderPush()`);
  const alerted=h.get('ui.last.textContent');
  assert.match(alerted,/连续失败 3 次/);
  assert.match(alerted,/连续失败已达到安全提醒阈值/);

  h.run(`push={enabled:true,serverEnabled:true,devices:[],otherApprovalDevices:1,
    lastDeliveredAt:${accepted},lastFailureAt:${failed},pauseUntil:0}; renderPush()`);
  const unknown=h.get('ui.last.textContent');
  assert.match(unknown,/连续失败次数未知/);
  assert.ok(unknown.includes(acceptedLabel));
  assert.ok(unknown.includes(failedLabel));
  assert.doesNotMatch(unknown,/已恢复|连续失败 0 次|安全提醒阈值/);

  h.run('push={enabled:true,serverEnabled:true,devices:[],otherApprovalDevices:1,failureCount:0,pauseUntil:0}; renderPush()');
  assert.equal(h.get('ui.last.textContent'),'最近尝试：尚无记录');
});
