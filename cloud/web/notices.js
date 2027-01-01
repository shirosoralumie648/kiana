const get = id => document.getElementById(id);
const category = {action:'需要处理',billing:'账单',security:'安全',progress:'任务进展',product:'产品公告'};
const channel = {inbox:'站内',email:'邮件',push:'推送'};
const resultText = {already_read:'已读，无需发送',accepted:'已受理',temporary:'暂时失败',rejected:'投递被拒绝',disabled:'已关闭',
  not_configured:'未配置',no_target:'无可用接收地址',expired:'通知已过期'};
const targets = {
  invitation:['有新的邀请','/overview'], billing_due:['有账单需要处理','/usage'],
  balance_low:['托管模型额度接近上限','/usage'], device_paired:['新设备已配对','/account'],
  device_revoked:['设备已撤销','/account'], api_key_created:['创建了访问密钥','/keys'],
  api_key_rotated:['轮换了访问密钥','/keys'], api_key_disabled:['禁用了访问密钥','/keys'],
  api_key_deleted:['删除了访问密钥','/keys'], task_progress:['有任务进展','/pm'],
  product_announcement:['有产品公告','/overview'],
};
const date = at => new Date(at).toLocaleString();
const status = get('notice-status');
let cursor = null;
let listRevision = 0;
let loadingMoreRevision = null;
let activeCategory = '';
let pendingRefreshRevision = null;
const locallyRead = new Set();
const rowsById = new Map();
const readControls = new Map();
const readBadges = new Map();
const linksById = new Map();
const hash = new URLSearchParams(location.hash.slice(1));
const fragment = hash.get('verify');
const challengeKey = 'kiana-notice-verification';
if (fragment !== null) {
  history.replaceState(null, '', '/notices');
  if (/^[A-Za-z0-9_-]{43}$/.test(fragment)) {
    sessionStorage.setItem(challengeKey,JSON.stringify({token:fragment,at:Date.now()}));
  }
}
const saved = JSON.parse(sessionStorage.getItem(challengeKey) ?? 'null');
const verify = saved && Date.now()-saved.at < 30*60_000 ? saved.token : null;
if (verify) {
  get('notice-verify').hidden = false;
} else sessionStorage.removeItem(challengeKey);
async function api(path='',method='GET',data) {
  const response = await fetch('/api/notices'+path,{method,credentials:'same-origin',
    headers:data ? {'Content-Type':'application/json'} : undefined,
    body:data ? JSON.stringify(data) : undefined});
  if (response.status === 204) return null;
  const payload = await response.json();
  if (response.ok) return payload;
  if (response.status === 401 || payload.error === 'recent_login_required') {
    get('notice-login').hidden = false;
    throw Error('请登录后继续。');
  }
  if (payload.error === 'expired_or_already_used') {
    sessionStorage.removeItem(challengeKey);
    get('notice-verify').hidden=true;
    throw Error('验证链接已过期、已使用或属于其他账号。');
  }
  if (payload.error === 'email_unavailable') throw Error('这个邮箱暂不可添加或重发。');
  throw Error('操作未完成，请稍后重试。');
}
const safely = fn => async event => {
  event?.preventDefault();
  status.textContent='';
  try { await fn(event); }
  catch (error) {status.textContent=error.message;}
};
const make = (type,text) => Object.assign(document.createElement(type),{textContent:text});
function button(label,handler) {
  const control=make('button',label);
  control.type='button';
  control.onclick=safely(async event=>{
    control.disabled=true;
    try {await handler(event);}
    finally {control.disabled=false;}
  });
  return control;
}

async function inbox(append=false) {
  if (append && pendingRefreshRevision!==null) return;
  const revision=append ? listRevision : ++listRevision;
  if (append && loadingMoreRevision===revision) return;
  const requestedCursor=append ? cursor : null;
  const selectedCategory=get('notice-category').value;
  const query=new URLSearchParams();
  if (selectedCategory) query.set('category',selectedCategory);
  if (requestedCursor) query.set('before',requestedCursor);
  if (append) loadingMoreRevision=revision;
  else pendingRefreshRevision=revision;
  try {
    const {items,before}=await api('?'+query);
    if (revision!==listRevision || (append && requestedCursor!==cursor)) return;
    const list=get('notice-items');
    let focusedId;
    if (!append) {
      for (const [id,row] of rowsById) {
        if (row.contains(document.activeElement)) {focusedId=id;break;}
      }
      list.replaceChildren();
      rowsById.clear();
      readControls.clear();
      readBadges.clear();
      linksById.clear();
    }
    for (const item of items) {
      const li=make('li','');
      rowsById.set(item.id,li);
      const isRead=Boolean(item.readAt)||locallyRead.has(item.id);
      const [label,path]=targets[item.kind]??['通知更新','/notices'];
      const link=make('a',label);
      linksById.set(item.id,link);
      link.href=path;
      link.onclick=event=>{
        if (item.readAt || locallyRead.has(item.id) || event.metaKey || event.ctrlKey || event.shiftKey) return;
        event.preventDefault();
        api('/read','POST',{id:item.id}).then(
          ()=>location.assign(path),
          ()=>location.assign(path),
        );
      };
      li.append(link,' · '+date(item.at));
      if (!isRead) {
        const control=button('标为已读',async()=>{
          const startedRow=rowsById.get(item.id);
          const startedWithFocus=Boolean(startedRow?.contains(document.activeElement));
          await api('/read','POST',{id:item.id});
          locallyRead.add(item.id);
          const currentRow=rowsById.get(item.id);
          const currentControl=readControls.get(item.id);
          if (!currentRow || !list.contains(currentRow)) return;
          const keepFocus=startedWithFocus&&currentRow.contains(document.activeElement);
          if (!currentControl || !currentRow.contains(currentControl)) {
            const currentLink=linksById.get(item.id);
            if (keepFocus && currentLink && currentRow.contains(currentLink)) currentLink.focus();
            return;
          }
          const read=make('span','已读');
          read.tabIndex=-1;
          read.setAttribute('role','status');
          currentControl.replaceWith(read);
          readControls.delete(item.id);
          readBadges.set(item.id,read);
          if (keepFocus) read.focus();
        });
        readControls.set(item.id,control);
        li.append(' ',control);
      } else if (locallyRead.has(item.id)) {
        const read=make('span','已读');
        read.tabIndex=-1;
        read.setAttribute('role','status');
        readBadges.set(item.id,read);
        li.append(' ',read);
      }
      list.append(li);
    }
    if (focusedId!==undefined) {
      (readBadges.get(focusedId)??readControls.get(focusedId)??linksById.get(focusedId))?.focus();
    }
    if (!append && items.length===0) list.append(make('li','暂无通知'));
    cursor=before;
    if (!append) activeCategory=selectedCategory;
    get('notice-more').hidden=!before;
  } catch (error) {
    if (!append && revision===listRevision) get('notice-category').value=activeCategory;
    throw error;
  } finally {
    if (append && loadingMoreRevision===revision) loadingMoreRevision=null;
    if (!append && pendingRefreshRevision===revision) pendingRefreshRevision=null;
  }
}
get('notice-category').onchange=safely(()=>inbox());
get('notice-more').onclick=safely(()=>inbox(true));
for (const [key,label] of Object.entries(category)) {
  get('notice-category').append(new Option(label,key));
}

function channelOption(key,row,name) {
  const label=make('label','');
  const checkbox=document.createElement('input');
  checkbox.type='checkbox';
  checkbox.name=name;
  checkbox.checked=Boolean(row?.[name]??(name==='inbox'));
  checkbox.disabled=name==='inbox' && ['billing','security'].includes(key);
  label.append(checkbox,channel[name]+' ');
  return label;
}

const formatMinute = ms => ms==null ? '' : [Math.floor(ms/60),ms%60].map(n=>String(n).padStart(2,'0')).join(':');
const minute = value => value ? Number(value.slice(0,2))*60+Number(value.slice(3)) : null;
const quietForm=get('notice-quiet');
async function settings() {
  const data=await api('/settings');
  get('notice-add-email').hidden=!data.mailEnabled;
  get('notice-mail-disabled').hidden=data.mailEnabled;
  get('notice-channels').replaceChildren(...data.categories.map(key=>{
    const row=data.preferences.find(item=>item.category===key);
    const form=make('form','');
    const field=make('fieldset','');
    field.append(make('legend',category[key]));
    for (const name of Object.keys(channel)) field.append(channelOption(key,row,name));
    field.append(make('button','保存'));
    form.append(field);
    form.onsubmit=safely(async()=>{
      const changes=Object.fromEntries(Object.keys(channel).map(name=>[name,form.elements[name].checked]));
      await api('/settings','PUT',{category:key,...changes});
      status.textContent='接收方式已保存。';
    });
    return form;
  }));
  get('notice-unread').elements.enabled.checked=Boolean(data.unreadProgressEmail);
  quietForm.elements.start.value=formatMinute(data.quiet?.start);
  quietForm.elements.end.value=formatMinute(data.quiet?.end);
  quietForm.elements.mode.value=data.quiet?.timezone ? 'local' : 'fixed';
  quietForm.elements.offset.value=data.quiet?.offset ?? -new Date().getTimezoneOffset();
  quietForm.elements.timezone.value=data.quiet?.timezone ?? Intl.DateTimeFormat().resolvedOptions().timeZone ?? '';
  const quietDate = stamp => {
    const zone=data.quiet?.timezone;
    const offset=data.quiet?.offset ?? 0;
    const shifted=zone ? stamp : stamp+offset*60_000;
    return new Date(shifted).toLocaleString('zh-CN',{timeZone:zone || 'UTC'})+
      (zone ? '（'+zone+'）' : '（UTC '+(offset>=0?'+':'')+offset+' 分钟）');
  };
  try {
    get('notice-quiet-next').textContent=data.quiet?.timeError ? '无法计算所选地区的时间，请检查设置。' :
      data.quiet?.nextStart ? '下次开始：'+quietDate(data.quiet.nextStart)+'；下次结束：'+quietDate(data.quiet.nextEnd) : '';
  } catch { get('notice-quiet-next').textContent='此浏览器无法显示所选地区时间，请检查设置。'; }

  get('notice-emails').replaceChildren(...data.emails.map(row=>{
    const state=row.blockedReason==='complaint'?'投诉后已停发，请更换邮箱':
      row.blockedReason==='bounce'?'退信后已停发，请更换邮箱':
      row.verifiedAt?(row.billing?'已验证 · 账单邮箱':'已验证'):'等待验证';
    const item=make('li',row.address+' · '+state+' ');
    if (!row.blockedReason && row.verifiedAt && !row.billing) {
      item.append(button('设为账单邮箱', async()=>{
        await api('/emails','PUT',{id:row.id}); await settings();
      }));
    }
    if (!row.verifiedAt && !row.blockedReason && data.mailEnabled) {
      item.append(button('重发验证',async()=>{
        await api('/emails/resend','POST',{id:row.id}); status.textContent='验证邮件已受理。';
      }));
    }
    item.append(button('移除',async()=>{await api('/emails','DELETE',{id:row.id}); await settings();}));
    return item;
  }));
  get('notice-delivery').replaceChildren(...data.delivery.map(row=>make('li',
    category[row.category]+' · '+channel[row.channel]+' · '+(resultText[row.result]??'处理完成')+' · '+date(row.at))));
}
get('notice-unread').onsubmit=safely(async()=>{
  await api('/settings','PUT',{unread_progress_email:get('notice-unread').elements.enabled.checked});
  status.textContent='进展邮件设置已保存。';
});
quietForm.onsubmit=safely(async()=>{
  const mode=quietForm.elements.mode.value;
  const timezone=quietForm.elements.timezone.value.trim();
  if (mode==='local') {
    try { if (!timezone) throw Error(); new Intl.DateTimeFormat('zh-CN',{timeZone:timezone}); }
    catch { throw Error('无法识别所选地区，请填写有效的 IANA 地区名称。'); }
  }
  try {
    await api('/settings','PUT',{start:minute(quietForm.elements.start.value),end:minute(quietForm.elements.end.value),
      offset:Number(quietForm.elements.offset.value),mode,...(mode==='local'?{timezone}:{})});
  } catch { throw Error('免打扰设置未保存，请检查时间、偏移和地区后重试。'); }
  await settings();
  status.textContent='免打扰设置已保存。';
});
get('notice-add-email').onsubmit=safely(async()=>{
  const form=get('notice-add-email');
  await api('/emails','POST',{address:form.elements.address.value});
  form.reset();
  await settings();
  status.textContent='验证邮件已受理。';
});
get('notice-verify').onsubmit=safely(async()=>{
  await api('/emails/verify','POST',{token:verify});
  sessionStorage.removeItem(challengeKey);
  get('notice-verify').hidden=true;
  await settings();
  status.textContent='邮箱已验证。';
});
await safely(async()=>{await settings(); await inbox();})();
