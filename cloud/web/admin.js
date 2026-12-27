import {ConsoleError,accountStatus,describe,loginHref,request} from './console-api.js';
import {confirmAction,dataTable,showState} from './console-components.js';
import {hostedModelFromForm,renameHostedRefs,replaceHosted} from './admin-hosted.js';

const id = name => document.getElementById(name);
const status=id('admin-status');
let revision, account, eventRows=[], searchModels=[], hostedModels=[], editingHostedId=null;
const display=(value)=>String(value ?? '—');
const split=(value)=>value.split(',').map(item=>item.trim()).filter(Boolean);
const cleanHosted=(list)=>list.map(model=>{const copy={...model};delete copy.keyConfigured;return copy;});
const write=(path,method,body)=>request(path,{method,body,headers:{'X-Kiana-Account':account}});
class FormError extends Error {}
function numberField(name,label) {
  const text=id(name).value.trim();
  if(text==='') throw new FormError(label+'不能为空。');
  const value=Number(text);
  if(!Number.isFinite(value)||value<0) throw new FormError(label+'必须是非负数字。');
  return value;
}

function report(error) {
  if (error instanceof FormError) { showState(status,'error',error.message); return; }
  const recent = error instanceof ConsoleError && error.code==='admin_recent_login_required';
  showState(status,'error',recent ? '请重新登录后操作。' : error.status===404 ? '页面不存在。' : describe(error));
  if (recent) {
    const link=document.createElement('a');
    link.href=loginHref();
    link.textContent='重新登录';
    status.append(link);
  }
}

function searchPrice(model) {
  if (model.webSearch !== true) return '不支持';
  return Number.isFinite(model.searchCostPer1000) ? `$${model.searchCostPer1000} / 1000 次` : '未提供价格';
}

function configFromForm() {
  const searchConfig={};
  for(const entry of searchModels) {
    const maxUses=Number(entry.limit.value)||null;
    searchConfig[entry.id]={enabled:entry.enabled.checked,maxUses};
  }
  const models=split(id('admin-models').value);
  return {models:models.length ? models : null,dailyLimit:Number(id('daily-limit').value)||null,
    registration:id('register').value,allowlist:split(id('admin-allowlist').value),
    webSearch:{disabled:id('web-search-disabled').checked,
      maxUses:Number(id('web-search-max-uses').value)||null,models:searchConfig},
    hostedModels:cleanHosted(hostedModels)};
}

function hostedFromForm() {
  const base=hostedModels.find(entry=>entry.id===editingHostedId);
  return hostedModelFromForm(base,{id:id('hosted-id').value.trim(),name:id('hosted-name').value.trim(),
    api:id('hosted-api').value,contextWindow:numberField('hosted-context','contextWindow'),
    maxTokens:numberField('hosted-max','maxTokens'),structuredOutput:id('hosted-structured').checked,
    input:numberField('hosted-input','输入价格'),output:numberField('hosted-output','输出价格'),
    endpoint:id('hosted-endpoint').value.trim(),secret:id('hosted-secret').value.trim()});
}

function fillHosted(model) {
  editingHostedId=model.id;
  id('hosted-id').value=model.id;
  id('hosted-name').value=model.name;
  id('hosted-api').value=model.api;
  id('hosted-endpoint').value=model.endpoint ?? '';
  id('hosted-secret').value=model.secret ?? '';
  id('hosted-context').value=model.contextWindow ?? '';
  id('hosted-max').value=model.maxTokens ?? '';
  id('hosted-structured').checked=model.structuredOutput ?? model.api==='openai-completions';
  id('hosted-input').value=model.cost?.input ?? 0;
  id('hosted-output').value=model.cost?.output ?? 0;
}

function dropHostedRefs(oldId,newId) {
  id('admin-models').value=renameHostedRefs(split(id('admin-models').value),oldId,newId).join(',');
  searchModels=searchModels
    .filter(entry=>entry.id!==oldId||newId!==undefined)
    .map(entry=>entry.id===oldId?{...entry,id:newId}:entry);
}

async function saveHosted(next) {
  renderConfig(await write('/api/admin/config','PUT',{revision,config:{...configFromForm(),
    hostedModels:cleanHosted(next)}}));
  editingHostedId=null;
  await loadAudit();
}

function renderHostedModels() {
  const rows=hostedModels.map(model=>{
    const edit=document.createElement('button');
    edit.type='button';
    edit.textContent='编辑';
    edit.addEventListener('click',()=>fillHosted(model));
    const remove=document.createElement('button');
    remove.type='button';
    remove.textContent='删除';
    remove.addEventListener('click',()=>{
      dropHostedRefs(model.id);
      saveHosted(hostedModels.filter(entry=>entry.id!==model.id)).catch(report);
    });
    const actions=document.createElement('span');
    actions.append(edit,remove);
    return [model.id,model.name,model.api,model.keyConfigured?'已配置':'缺失',actions];
  });
  id('hosted-models').replaceChildren(rows.length
    ? dataTable('管理员添加的模型',['ID','名称','协议','密钥','操作'],rows)
    : document.createTextNode('还没有管理员添加的模型。'));
}

function renderConfig(data) {
  revision=data.revision;
  editingHostedId=null;
  id('register').value=data.config.registration;
  id('admin-allowlist').value=data.config.allowlist.join(',');
  id('daily-limit').value=data.config.dailyLimit ?? '';
  id('admin-models').value=data.config.models?.join(',') ?? '';
  const webSearch=data.config.webSearch ?? {};
  id('web-search-disabled').checked=Boolean(webSearch.disabled);
  id('web-search-max-uses').value=webSearch.maxUses ?? '';
  searchModels=[];
  const searchRows=data.availableModels.filter(model=>model.webSearch===true).map(model=>{
    const entry=webSearch.models?.[model.id] ?? {};
    const enabled=document.createElement('input');
    enabled.type='checkbox';
    enabled.checked=entry.enabled!==false;
    enabled.setAttribute('aria-label',model.name+' 允许联网搜索');
    const limit=document.createElement('input');
    limit.type='number';
    limit.min='1';
    limit.max='100';
    limit.value=entry.maxUses ?? '';
    limit.setAttribute('aria-label',model.name+' 每次请求搜索上限');
    searchModels.push({id:model.id,enabled,limit});
    const label=document.createElement('label');
    label.append(enabled,' 允许 ',document.createTextNode(model.name));
    return [model.id,label,limit];
  });
  id('admin-web-search-models').replaceChildren(searchRows.length
    ? dataTable('按模型控制联网搜索',['ID','允许搜索','每次请求上限'],searchRows)
    : document.createTextNode('当前没有支持联网搜索的模型。'));
  id('admin-model-list').replaceChildren(dataTable('环境中的模型',['ID','名称','协议','密钥','联网搜索','搜索单价','来源'],
    data.availableModels.map(model=>[model.id,model.name,model.api,model.keyConfigured?'已配置':'缺失',
      model.webSearch===true?'支持':'不支持',searchPrice(model),model.hosted?'管理员添加':'环境'])));
  hostedModels=data.config.hostedModels ?? [];
  renderHostedModels();
  id('rollback').disabled=!revision;
}

async function loadAudit() {
  const result=await request('/api/admin/audit',{query:{kind:id('audit-kind').value}});
  eventRows=result.events;
  id('admin-audit').replaceChildren(dataTable('操作记录',['时间','操作者','类别','操作','修改前','修改后'],
    eventRows.map(row=>[new Date(row.at).toLocaleString(), row.actor,row.kind,row.operation,display(row.beforeValue),display(row.afterValue)])));
}

function accountControl(row) {
  const group=document.createElement('form');
  const daily=document.createElement('input');
  daily.type='number';
  daily.min='1';
  daily.max='1000000';
  daily.value=row.dailyLimit ?? '';
  daily.setAttribute('aria-label','每日请求上限');
  const toggle=document.createElement('input');
  toggle.type='checkbox';
  toggle.checked=Boolean(row.disabled);
  const label=document.createElement('label');
  label.append(toggle,' 停用');
  const send=document.createElement('button');
  send.textContent='保存';
  group.append(daily,label,send);
  group.addEventListener('submit',async event=>{
    event.preventDefault();
    if (toggle.checked!==Boolean(row.disabled) && !await confirmAction({
      title:'更改账号状态？',message:'停用会使目前的会话和设备凭据失效。',confirmLabel:'确认'
    })) return;
    try {
      await write('/api/admin/accounts','PUT',{
        accountId:row.id,revision:row.revision ?? 0,disabled:toggle.checked,dailyLimit:Number(daily.value)||null
      });
      await load();
    } catch(error) { report(error); }
  });
  return group;
}

async function load() {
  showState(status,'loading');
  try {
    account=(await accountStatus()).accountId;
    const [configuration,usage]=await Promise.all([request('/api/admin/config'),request('/api/admin/accounts')]);
    renderConfig(configuration);
    id('admin-accounts').replaceChildren(dataTable('账号',['账号 ID','注册时间','请求','估计费用（微美元）','设置'],
      usage.accounts.map(row=>[row.id,new Date(row.createdAt).toLocaleDateString(),display(row.requests),display(row.costMicros),accountControl(row)])));
    id('admin-model-usage').replaceChildren(dataTable('模型用量',['模型','请求','估计费用（微美元）'],
      usage.models.map(row=>[row.model,display(row.requests),display(row.costMicros)])));
    await loadAudit();
    id('admin-content').hidden=false;
    showState(status,'ready','已读取管理员配置。');
  } catch(error) {
    id('admin-content').hidden=true;
    report(error);
  }
}
id('env-models').addEventListener('click',()=>{id('admin-models').value='';});
id('admin-config').addEventListener('submit',async event=>{
  event.preventDefault();
  try {
    renderConfig(await write('/api/admin/config','PUT',{revision,config:configFromForm()}));
    await loadAudit();
  } catch(error) { report(error); }
});
id('hosted-model-form').addEventListener('submit',async event=>{
  event.preventDefault();
  try {
    const model=hostedFromForm();
    if(editingHostedId!==null&&editingHostedId!==model.id&&hostedModels.some(entry=>entry.id===model.id)) {
      showState(status,'error','已存在编号为 '+model.id+' 的模型，请换一个编号。');
      return;
    }
    if(editingHostedId!==null&&editingHostedId!==model.id) dropHostedRefs(editingHostedId,model.id);
    await saveHosted(replaceHosted(hostedModels,editingHostedId,model));
  } catch(error) { report(error); }
});
id('hosted-probe').addEventListener('click',async()=>{
  const modelId=id('hosted-id').value.trim();
  if(!hostedModels.some(entry=>entry.id===modelId)) {
    showState(status,'error','这个模型还没有保存，请先保存再测试连接。');
    return;
  }
  try {
    const result=await write('/api/admin/models/probe','POST',{model:modelId});
    showState(status,result.ok?'ready':'error',result.ok?'连接成功。':`连接失败：${result.reason}`);
  } catch(error) { report(error); }
});
id('rollback').addEventListener('click',async()=>{
  if (!await confirmAction({title:'恢复上一版本？',message:'恢复会创建一条新版本和操作记录。',confirmLabel:'恢复'})) return;
  try {
    renderConfig(await write('/api/admin/config/rollback','POST',{revision}));
    await loadAudit();
  } catch(error) { report(error); }
});
id('audit-kind').addEventListener('change',()=>loadAudit().catch(report));
id('audit-export').addEventListener('click',()=>{
  const url=URL.createObjectURL(new Blob([JSON.stringify(eventRows)],{type:'application/json'}));
  const link=document.createElement('a');
  link.href=url;
  link.download='kiana-admin-audit.json';
  link.click();
  setTimeout(()=>URL.revokeObjectURL(url),1000);
});
load();
