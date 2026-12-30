'use strict';
// Reminders are stored per account, not in subscription push preferences.
let reminders=[], reminderTimer=0, reminderBusy=false, reminderTarget=null, reminderEpoch=0, reminderVisibility=0;
let reminderRead=0;
const reminderInFlight=new Set();
const reminderRows=new Map(), reminderChecked=new Set();
const reminderUnknown=new Set(), reminderShown=new Set(), reminderDrafts=new Map();
const reminderKey=(task,card)=>[task.taskId,card.requestId,card.instanceId].join('\u0000');
function reminderReset(){
  clearTimeout(reminderTimer);reminderTimer=0;reminderEpoch++;reminderBusy=false;
  reminderInFlight.clear();reminderRows.clear();reminderChecked.clear();reminders=[];reminderTarget=null;reminderUnknown.clear();reminderShown.clear();reminderDrafts.clear();document.querySelector('#approval-reminders')?.replaceChildren();
}
async function reminderApi(op, data={}){
  const response=await fetch('/api/pm/reminders',{method:'POST',headers:{...accountHeaders(),'content-type':'application/json'},cache:'no-store',redirect:'error',signal:AbortSignal.timeout(8000),body:JSON.stringify({op,...data})});
  if(!response.ok)throw new Error('reminder unavailable');
  return response.json();
}
function reminderIdentity(task,card){return {task_id:task.taskId,request_id:card.requestId,instance_id:card.instanceId};}
function reminderControls(task,card){
  const box=node('div',undefined,'reminder-controls');
  const saved=reminders.find(item=>reminderKey(task,card)===reminderKey({taskId:item.taskId},item));
  box.append(fact(pmText('仅在线工作台提醒；截止时间 ','Reminders appear only in the online workspace; expires ')+new Date(card.expiresAt).toLocaleString()));
  if(saved)box.append(fact(pmText('提醒时间：','Reminder: ')+new Date(saved.dueAt).toLocaleString()));
  const input=document.createElement('input');input.type='datetime-local';input.step='1';
  input.setAttribute('aria-label',pmText('提醒我再看的时间','Remind me at'));
  if(typeof focusIdentity==='function')focusIdentity(input,task.taskId,'reminder:time',card.requestId,card.instanceId);
  const key=reminderKey(task,card);
  const zone=Intl.DateTimeFormat().resolvedOptions().timeZone||'';
  if(reminderDrafts.has(key))input.value=reminderDrafts.get(key).value;
  else if(saved){const d=new Date(saved.dueAt);input.value=new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,19);}
  input.oninput=()=>reminderDrafts.set(key,{value:input.value,zone});
  const save=button(saved?pmText('修改提醒','Change reminder'):pmText('提醒我再看','Remind me'),async()=>{
    const epoch=reminderEpoch;
    const draftZone=reminderDrafts.get(key)?.zone??zone;
    if(!draftZone||draftZone!==(Intl.DateTimeFormat().resolvedOptions().timeZone||''))return warn(pmText('本机时区已变化或无法确定，请重新填写提醒时间。','Your time zone changed or is unavailable. Re-enter the reminder time.'));
    const due=Date.parse(input.value);
    if(!Number.isFinite(due)||due<=Date.now()||due>=Number(card.expiresAt))return warn(pmText('请选择当前时间之后、截止时间之前的时间。','Choose a time after now and before expiry.'));
    try{await reminderApi('set',{...reminderIdentity(task,card),due_at:due,revision:saved?.revision??null});if(epoch!==reminderEpoch)return;reminderDrafts.delete(key);await reminderLoad();}
    catch{if(epoch===reminderEpoch)warn(pmText('未能保存提醒，请刷新后核对审批和时间。','Could not save the reminder. Refresh and check the approval and time.'));}
  });
  if(typeof focusIdentity==='function')focusIdentity(save,task.taskId,'reminder:save',card.requestId,card.instanceId);
  box.append(input,save);
  if(saved){const remove=button(pmText('撤掉提醒','Remove reminder'),async()=>{
    const epoch=reminderEpoch;
    try{await reminderApi('delete',{...reminderIdentity(task,card),revision:saved.revision});if(epoch!==reminderEpoch)return;reminderDrafts.delete(key);await reminderLoad();}
    catch{if(epoch===reminderEpoch)warn(pmText('未能撤掉提醒，请重试。','Could not remove the reminder. Try again.'));}
  });
  if(typeof focusIdentity==='function')focusIdentity(remove,task.taskId,'reminder:delete',card.requestId,card.instanceId);
  box.append(remove);}
  return box;
}
function pruneReminderRows(){
  for(const [rev,{item,status,row}] of reminderRows){
    if(!reminderActive(item)||(status==='unknown'&&!reminders.some(r=>r.revision===rev))){
      row.remove();reminderRows.delete(rev);
    }
  }
}
function scheduleReminderCheck(){
  if(reminderBusy||document.hidden||!account||!view)return;
  clearTimeout(reminderTimer);
  const now=Date.now();
  let delay=15000;
  for(const item of reminders){
    if(item.expiresAt<=now||reminderInFlight.has(item.revision)||reminderChecked.has(item.revision))continue;
    delay=Math.min(delay,Math.max(0,item.dueAt-now));
  }
  for(const {item} of reminderRows.values())delay=Math.min(delay,Math.max(0,item.expiresAt-now));
  reminderTimer=setTimeout(reminderCheck,delay);
}
async function reminderLoad(){
  const epoch=reminderEpoch, read=++reminderRead;
  const data=await reminderApi('list');
  if(epoch!==reminderEpoch||read!==reminderRead)return;
  const next=data.reminders||[];
  const changed=JSON.stringify(reminders)!==JSON.stringify(next);
  reminders=next;pruneReminderRows();scheduleReminderCheck();
  if(view&&changed)renderCards();
}
function reminderActive(item){
  return item.expiresAt>Date.now() && approvalQueue(view).some(({task,card})=>
    task.taskId===item.taskId && card.requestId===item.requestId &&
    card.instanceId===item.instanceId && approvalState(card,view)==='active');
}
function reminderNotice(item,status){
  const container=document.querySelector('#approval-reminders');
  reminderRows.get(item.revision)?.row.remove();
  const row=node('div');
  reminderRows.set(item.revision,{item,status,row});
  const dismiss=()=>{row.remove();if(reminderRows.get(item.revision)?.row===row)reminderRows.delete(item.revision);};
  row.append(node('span',status==='unknown'?pmText('无法核实审批提醒，请在执行设备核对。','Cannot verify this approval reminder; check the executor.'):
    pmText('审批提醒：','Approval reminder: ')+item.taskId+' · '+item.requestId));
  if(status==='pending')row.append(button(pmText('回到这条审批','Open this approval'),async()=>{
    const epoch=reminderEpoch;
    const refreshed=await refresh();
    if(epoch!==reminderEpoch)return;
    const match=refreshed.ok && reminderActive(item);
    if(!match){warn(pmText('这条审批已变化或暂不可用，请核对状态。','This approval changed or is unavailable. Check its status.'));dismiss();return;}
    reminderTarget=item;showTab('needs');
    const card=document.querySelector('#approval-queue .approval-card');
    card?.scrollIntoView({block:'nearest'});card?.focus();dismiss();
  }));
  row.append(button(pmText('关闭','Dismiss'),dismiss));container.append(row);return row;
}
async function reminderCheck(){
  reminderTimer=0;
  if(reminderBusy||!view||!account||document.hidden)return;
  pruneReminderRows();
  reminderBusy=true;
  const epoch=reminderEpoch;
  try{
    await reminderLoad();
  }catch{
    if(epoch===reminderEpoch){
      for(const item of reminders)if(item.dueAt<=Date.now())reminderChecked.add(item.revision);
      warn(pmText('暂时无法核实审批提醒。','Unable to verify approval reminders right now.'));
      reminderBusy=false;scheduleReminderCheck();
    }
    return;
  }
  if(epoch!==reminderEpoch)return;
  reminderBusy=false;
  if(document.hidden)return;
  const now=Date.now(), due=reminders.filter(x=>x.dueAt<=now&&x.expiresAt>now);
  reminderChecked.clear();
  for(const item of due)reminderChecked.add(item.revision);
  // Only the list read is shared. A slow executor must not block other due times.
  const checks=due.filter(item=>!reminderInFlight.has(item.revision)&&reminderActive(item)).map(checkReminderItem);
  scheduleReminderCheck();
  await Promise.all(checks);
  if(epoch!==reminderEpoch||document.hidden)return;
  try{await reminderLoad();}
  catch{if(epoch===reminderEpoch)warn(pmText('暂时无法核实审批提醒。','Unable to verify approval reminders right now.'));}
}
async function checkReminderItem(item){
  const epoch=reminderEpoch, probeVisibility=reminderVisibility;
  reminderInFlight.add(item.revision);
  try{
    const id={task_id:item.taskId,request_id:item.requestId,instance_id:item.instanceId,revision:item.revision};
    let result=await reminderApi('start',id);
    if(epoch!==reminderEpoch||document.hidden||probeVisibility!==reminderVisibility)return;
    if(result.status==='waiting'){
      const probe=result.probeId;
      for(let i=0;i<12&&result.status==='waiting';i++){
        await new Promise(resolve=>setTimeout(resolve,1000));
        if(epoch!==reminderEpoch||document.hidden||probeVisibility!==reminderVisibility)return;
        const started=performance.now(), visibility=reminderVisibility;
        result=await reminderApi('claim',{...id,probe_id:probe});
        if(result.status==='pending'){result.untilMonotonic=started+29000;result.visibility=visibility;}
      }
    }
    if(epoch!==reminderEpoch)return;
    if(result.status==='pending'){
      const held={item,id,claimId:result.claimId,until:result.claimUntil-1000,untilMonotonic:result.untilMonotonic,visibility:result.visibility};
      if(document.hidden||result.visibility!==reminderVisibility){try{await reminderApi('release',{...id,claim_id:result.claimId});}catch{}}
      else await reminderDeliver(held);
    }
    else if(result.status==='unknown'&&probeVisibility===reminderVisibility&&reminderActive(item)&&!reminderUnknown.has(item.revision)){reminderUnknown.add(item.revision);reminderNotice(item,'unknown');}
  }catch{
    if(epoch===reminderEpoch)warn(pmText('暂时无法核实审批提醒。','Unable to verify approval reminders right now.'));
  }finally{
    if(epoch===reminderEpoch){
      reminderInFlight.delete(item.revision);
      if(probeVisibility!==reminderVisibility)reminderChecked.delete(item.revision);
      scheduleReminderCheck();
    }
  }
}
async function reminderDeliver(held){
  const epoch=reminderEpoch;
  if(document.hidden){try{await reminderApi('release',{...held.id,claim_id:held.claimId});}catch{}return;}
  if(Date.now()>=held.until||performance.now()>=held.untilMonotonic)return;
  const valid=await reminderApi('validate',{...held.id,claim_id:held.claimId});
  if(epoch!==reminderEpoch)return;
  if(document.hidden||held.visibility!==reminderVisibility||!reminderActive(held.item)){try{await reminderApi('release',{...held.id,claim_id:held.claimId});}catch{}return;}
  if(!valid.ok||Date.now()>=held.until||performance.now()>=held.untilMonotonic)return;
  let row=null;
  if(!reminderShown.has(held.item.revision)){reminderShown.add(held.item.revision);row=reminderNotice(held.item,'pending');}
  try{
    const ack=await reminderApi('ack',{...held.id,claim_id:held.claimId});
    if(epoch!==reminderEpoch)return;
    if(!ack.ok){row?.remove();reminderRows.delete(held.item.revision);reminderShown.delete(held.item.revision);warn(pmText('提醒已变化，请刷新后核对。','The reminder changed. Refresh and check.'));}
  }catch{if(epoch===reminderEpoch)warn(pmText('提醒确认失败，稍后可能再次出现。','Could not confirm the reminder; it may appear again.'));}
}
function reminderSync(){
  pruneReminderRows();
  if(view){const live=new Set(approvalQueue(view).map(({task,card})=>reminderKey(task,card)));
    for(const key of reminderDrafts.keys())if(!live.has(key))reminderDrafts.delete(key);}
  if(!reminderTimer&&!reminderBusy)reminderCheck();
}
document.addEventListener('visibilitychange',()=>{reminderVisibility++;if(!document.hidden){clearTimeout(reminderTimer);reminderTimer=0;reminderSync();}});
