import {accountStatus, request, describe, loginHref} from './console-api.js';

const endpoint='/api/account/keys';
const byId=id=>document.getElementById(id);
const form=/** @type {HTMLFormElement} */(byId('create-key'));
const controls=form.querySelector('fieldset');
const login=/** @type {HTMLAnchorElement} */(byId('key-login'));
const secret=byId('secret');
const reveal=/** @type {HTMLDialogElement} */(byId('reveal'));
const rotation=/** @type {HTMLDialogElement} */(byId('rotation'));
const rotateForm=/** @type {HTMLFormElement} */(byId('rotate-key'));
const list=byId('key-list');
const status=byId('key-status');
const day=86_400_000;
let account, pending=false, generation=0, timer;
const when=stamp=>stamp?new Date(stamp).toLocaleString():'尚未使用';

function clearSecret() {
  clearTimeout(timer);
  secret.textContent='';
  byId('copy').textContent='复制密钥';
}
function clear() {
  ++generation;
  account=undefined;
  pending=false;
  controls.disabled=true;
  clearSecret();
  if(reveal.open) reveal.close();
  if(rotation.open) rotation.close();
  list.replaceChildren();
  form.reset();
}
function failure(error) {
  if (error.status===401 || error.code==='recent_login_required' || error.status===403) {
    clear();
    login.href=loginHref();
    login.hidden=false;
    status.textContent='修改密钥需要最近 10 分钟内验证过的账号，请重新登录。';
  } else {
    status.textContent=error.code==='api_key_conflict'?'密钥状态已变化或数量已达 100 个。请刷新列表。':
      error.code==='invalid_request'?'请检查模型 ID、额度和到期时间。密钥最长有效期为 366 天。':describe(error);
  }
}
function button(label,action) {
  const btn=document.createElement('button');
  btn.type='button';
  btn.textContent=label;
  btn.addEventListener('click',action);
  return btn;
}
function render(key,now) {
  const card=document.createElement('article');
  card.className='console-card';
  const title=document.createElement('h3');
  const state=key.disabledAt?'已停用':key.expiresAt<=now?'已到期':key.successor?'轮换中':'使用中';
  title.textContent=key.name+' · '+state;
  const meta=document.createElement('p');
  meta.textContent=key.prefix+'…　最近使用 '+when(key.lastUsedAt)+'　到期 '+when(key.expiresAt);
  const usage=document.createElement('p');
  usage.textContent='今日 '+key.today+' / '+(key.dailyLimit??'账号上限')+'　本月 '+key.month+' 次　'+
    (key.models.join('、')||'全部托管模型')+(key.usageRead?'　可读用量':'')+
    (key.allowWebSearch?'　允许联网搜索':'　不允许联网搜索');
  const actions=document.createElement('div');
  actions.className='key-actions';
  const logs=document.createElement('a');
  logs.href='/requests?'+new URLSearchParams({key:key.id});
  logs.textContent='请求记录';
  actions.append(logs);
  if (!key.disabledAt&&key.expiresAt>now) {
    if (!key.successor) actions.append(button('轮换',()=>{
      rotateForm.reset();
      rotateForm.dataset.id=key.id;
      byId('rotate-title').textContent='轮换 '+key.name;
      rotation.showModal();
    }));
    actions.append(button('停用',()=>{
      if(confirm('停用 '+key.name+' 后，新请求立即失效。确认停用？')) void change({action:'disable',id:key.id});
    }));
  }
  actions.append(button('删除',()=>{
    if(confirm('确认永久删除 '+key.name+'？已受理的请求仍会结束并计量。')) void change({action:'delete',id:key.id});
  }));
  card.append(title,meta,usage,actions);
  return card;
}
const headers=()=>({'X-Kiana-Account':account});
async function load() {
  const current=++generation;
  try {
    const user=await accountStatus();
    if(current!==generation)return;
    if(account&&account!==user.accountId) {
      clear();
      return load();
    }
    account=user.accountId;
    const result=await request(endpoint,{headers:headers()});
    if(current!==generation)return;
    list.replaceChildren(...result.keys.map(row=>render(row,result.now)));
    login.hidden=true;
    controls.disabled=false;
    status.textContent=result.keys.length?'共 '+result.keys.length+' 个密钥。':'还没有密钥。';
    const expiry=/** @type {HTMLInputElement} */(form.elements.namedItem('expiry'));
    if(!expiry.value) {
      const date=new Date(Date.now()+90*day);
      expiry.value=new Date(+date-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
    }
  } catch(error) { if(current===generation)failure(error); }
}
async function change(body) {
  if(!account||pending)return;
  // Ignore any list refresh started before this change.
  const current=++generation;
  pending=true;
  controls.disabled=true;
  const actions=list.querySelectorAll('button');
  for(const action of actions)action.disabled=true;
  try {
    const result=await request(endpoint,{method:'POST',headers:headers(),body});
    if(current!==generation)return;
    // A confirmed rotation can retire the key whose buttons are still on screen.
    list.replaceChildren();
    status.textContent='正在更新密钥列表…';
    if(result.key) {
      const live=await accountStatus();
      if(current!==generation)return;
      if(live.accountId!==account||document.hidden) {clear();return;}
      form.reset();
      secret.textContent=result.key;
      reveal.showModal();
      timer=setTimeout(()=>{clearSecret();reveal.close();},120000);
    }
    await load();
  } catch(error) { if(current===generation)failure(error); }
  finally {
    pending=false;
    controls.disabled=!account;
    for(const action of actions)action.disabled=false;
  }
}
form.addEventListener('submit',event=>{
  event.preventDefault();
  const values=new FormData(form);
  const args={action:'create',name:String(values.get('name')).trim(),
    expiresAt:Date.parse(String(values.get('expiry'))),dailyLimit:Number(values.get('limit'))||null,
    usageRead:values.has('usage'),allowWebSearch:values.has('webSearch'),
    models:String(values.get('models')).split(/[,，]/u).map(x=>x.trim()).filter(Boolean)};
  void change(args);
});
rotateForm.addEventListener('submit',event=>{
  event.preventDefault();
  const values=new FormData(rotateForm);
  const days=Number(values.get('days')),hours=Number(values.get('hours'));
  if(days*24<=hours){alert('新密钥有效期需长于并存时间。');return;}
  rotation.close();
  void change({action:'rotate',id:rotateForm.dataset.id,overlapMs:hours*3600000,expiresAt:Date.now()+days*day});
});
byId('cancel-rotation').addEventListener('click',()=>rotation.close());
byId('copy').addEventListener('click',async()=>{
  try {await navigator.clipboard.writeText(secret.textContent);byId('copy').textContent='已复制';}
  catch {byId('copy').textContent='请手动选择密钥复制';}
});
reveal.addEventListener('close',clearSecret);
window.addEventListener('pagehide',clear);
document.addEventListener('visibilitychange',()=>{
  if(document.hidden){clearSecret();reveal.close();}
  else if(!pending)void load();
});
window.addEventListener('pageshow',e=>{if(e.persisted)void load();});
void load();
