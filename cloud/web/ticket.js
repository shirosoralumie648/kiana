import {request} from './console-api.js';
import {confirmAction,dataTable,showState} from './console-components.js';
import {failure,summary,time} from './console-data-page.js';

const id=new URLSearchParams(location.search).get('id')??'';
const state=document.getElementById('state');
const host=document.getElementById('ticket');
let current,loading=false,socket,owner='',timer;
const labels={
  queued:'排队',running:'运行中',accepted:'通过验收',needs_review:'待核对',
  failed:'失败',cancelled:'已取消', passed:'通过',unverified:'未验证'
};

function heading(label){
  const element=document.createElement('h2');element.textContent=label;return element;
}
function link(id,label){
  const a=document.createElement('a');a.href='/ticket?'+new URLSearchParams({id});
  a.textContent=label;return a;
}

function draw(next){
  const {ticket,timeline}=next;
  const title=heading(ticket.objective);
  const details=document.createElement('div');
  summary(details,'工单状态',[
    {label:'状态',value:labels[ticket.state]??'未知'},
    {label:'项目',value:ticket.project??'—'},
    {label:'设备',value:ticket.device??'—'},
    {label:'最近更新',value:time(ticket.updatedAt)},
    {label:'权限',value:ticket.access+(ticket.network?' · 联网':'')}
  ]);
  host.replaceChildren(title,details);
  if(ticket.attention){const note=document.createElement('p');note.textContent=ticket.attention;host.append(note);}
  if(ticket.lateResult){
    const late=document.createElement('p');
    late.textContent='已取消后收到补报 · '+time(ticket.lateResult.receivedAt)+' · '+ticket.lateResult.status;
    host.append(late);
  }
  host.append(heading('执行时间线'));
  const accuracy={created:'创建',assigned:'派给设备',execution_acknowledged:'设备接单',state_changed:'状态变化',approval_changed:'审批变化',receipt_recorded:'验收回执',late_result:'取消后补报'};
  if(timeline.length){
    host.append(dataTable('宿主记录',['发生时间','事件','设备','说明'],timeline.map(event=>[
      time(event.at),accuracy[event.kind]??event.kind,event.device??'—',labels[event.detail]??event.detail??'—'
    ])));
  }else{const missing=document.createElement('p');missing.textContent='当时未记录时间线。';host.append(missing);}
  const checks=ticket.receipt?.checkResults;
  const rows=Array.isArray(checks)&&checks.length===ticket.acceptanceCriteria.length?checks:[];
  host.append(heading('验收条件'),dataTable('设备回执',['条件','结果'],ticket.acceptanceCriteria.map((criterion,index)=>[
    criterion,labels[rows[index]?.status]??labels.unverified
  ])));
  if(ticket.approvals?.length)host.append(heading('待审批'),dataTable('设备提交的审批',['操作','原因','截止时间'],ticket.approvals.map(item=>[
    item.tool,item.reason,time(item.expiresAt)
  ])));
  if(next.approvalHistory?.length){
    const actors={browser:'网页登录会话',device:'受信任设备',executor:'执行设备'};
    const decisions={once:'允许本次',ticket:'本工单允许',deny:'拒绝',closed:'执行设备关闭审批'};
    host.append(heading('已记录的审批决定'),dataTable('审批决定',['发生时间','来源','执行设备','工具','决定'],
      next.approvalHistory.map(item=>[time(item.decidedAt),
        (actors[item.actorKind]??'—')+(item.actorDevice?' · '+item.actorDevice:''),
        item.executorDevice??'—',item.tool,decisions[item.outcome]??'待确认'])));
  }
  if(next.redispatchedFrom?.taskId)host.append(link(next.redispatchedFrom.taskId,'查看原工单'));
  for(const item of next.redispatchedTo??[])host.append(document.createTextNode(' · '),link(item.taskId,'查看重派工单'));
  if(['queued','running'].includes(ticket.state))host.append(control('取消派工',()=>cancel(next)));
  if(['failed','needs_review','cancelled'].includes(ticket.state)&&ticket.project)host.append(rerun(next));
  if(ticket.state==='queued'){const a=document.createElement('a');a.href='/pm#active';a.textContent='返回管家选择或更换设备';host.append(a);}
}

function control(text,handle){
  const button=document.createElement('button');button.type='button';button.textContent=text;
  button.addEventListener('click',handle);return button;
}

async function send(next,action){
  if(!current||current.revision!==next.revision){
    showState(state,'error','工单或账号状态已变化，请重新核对。',load);return;
  }
  try{
    const result=await request('/api/pm',{method:'POST',headers:{
      'X-Kiana-Pm-Revision':String(next.revision),'X-Kiana-Account':owner
    },body:{id:crypto.randomUUID(),action}});
    if(action.type==='redispatch'){
      const previous=new Set((next.redispatchedTo??[]).map(row=>row.taskId));
      await load();
      const newest=current?.redispatchedTo?.find(row=>!previous.has(row.taskId));
      if(newest)location.assign(link(newest.taskId,'').href);
    }else if(result)await load();
  }catch(error){failure(state,error,load);}
}

async function cancel(next){
  if(await confirmAction({title:'取消派工',message:'设备可能已经产生改动。取消后仍应核对已执行的工作。',confirmLabel:'确认取消'})){
    await send(next,{type:'cancel',taskId:id});
  }
}

function rerun(next){
  const {ticket}=next;
  const panel=document.createElement('details');
  const label=document.createElement('summary');label.textContent='按原要求或编辑后重派';
  const objective=document.createElement('textarea');objective.value=ticket.objective;objective.maxLength=4096;objective.setAttribute('aria-label','重派任务要求');
  const criteria=document.createElement('textarea');criteria.value=ticket.acceptanceCriteria.join('\n');criteria.setAttribute('aria-label','重派验收条件');
  const button=control('创建待派工工单',async()=>{
    if(await confirmAction({title:'核对重新派工',message:objective.value+'。新工单随后仍需确认设备和权限。',confirmLabel:'确认建立'})){
      await send(next,{type:'redispatch',taskId:id,objective:objective.value.trim(),project:ticket.project,
        access:ticket.access,network:ticket.network,acceptanceCriteria:criteria.value.split('\n').map(item=>item.trim()).filter(Boolean),confirmed:true});
    }
  });
  panel.append(label,objective,criteria,button);
  return panel;
}

async function load(){
  if(loading)return;
  if(!/^[A-Za-z0-9_.-]{1,96}$/u.test(id)){
    showState(state,'empty','缺少有效的工单编号。');return;
  }
  loading=true;
  try{
    if(!owner)owner=(await request('/api/auth/status')).accountId;
    const next=await request('/api/pm/tickets/'+encodeURIComponent(id),{headers:{'X-Kiana-Account':owner}});
    showState(state,'ready','');
    if(current?.revision!==next.revision || JSON.stringify(current?.approvalHistory)!==JSON.stringify(next.approvalHistory)){
      for(const dialog of document.querySelectorAll('dialog[open]')) dialog.close('cancel');
      current=next;draw(next);
    }
    if(!socket)watch();
  }catch(error){
    if([401,403,404].includes(/** @type {{status?:number}} */(error)?.status)){
      host.replaceChildren();current=undefined;owner='';socket?.close();
      for(const dialog of document.querySelectorAll('dialog[open]'))dialog.close('cancel');
    }
    failure(state,error,load);
  }finally{loading=false;}
}
function watch(){
  const address=new URL('/api/pm/watch',location.href);
  address.protocol=address.protocol==='https:'?'wss:':'ws:';
  try{socket=new WebSocket(address);}catch{return;}
  socket.onmessage=event=>{if(event.data==='refresh')void load();};
  socket.onclose=()=>{socket=undefined;};
}
timer=setInterval(()=>{if(!document.hidden&&!socket)void load();},1500);
window.addEventListener('pagehide',()=>{clearInterval(timer);socket?.close();});
void load();
