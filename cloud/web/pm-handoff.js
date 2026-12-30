'use strict';
// The handoff token stays in this browser session and account. It is never
// inferred from the draft text or attached to another account's request.
(() => {
  const panel=document.getElementById('pm-handoff');
  const target=document.getElementById('pm-handoff-target');
  const status=document.getElementById('pm-handoff-status');
  const list=document.getElementById('pm-handoff-list');
  const restore=document.getElementById('pm-handoff-restore');
  const restoreReceived=document.getElementById('pm-handoff-restore-received');
  const resume=document.getElementById('pm-handoff-resume');
  const detach=document.getElementById('pm-handoff-detach');
  const forgetReceived=document.getElementById('pm-handoff-forget-received');
  let working=false, loading=false, last=0, shownOwner='', generation=0, transfers=null;
  function reset(){
    generation++;transfers=null;shownOwner=account;last=0;loading=false;
    list.replaceChildren();target.replaceChildren();status.textContent='';detach.hidden=true;
    restoreAvailable();
  }
  const key=(kind,owner=account)=>`kiana.pm.handoff.${owner}.${kind}`;
  const read=(kind)=>{try{return sessionStorage.getItem(key(kind))||'';}catch{return '';}};
  const active=()=>{try{return JSON.parse(read('active')||'null');}catch{return null;}};
  const retaining=()=>typeof draftEnabled!=='function'||draftEnabled();
  const show=text=>{status.textContent=text;};
  const action=(label,handler)=>{const b=document.createElement('button');b.type='button';b.textContent=label;b.onclick=handler;return b;};
  const describe=s=>[s.browser||'浏览器',s.os||'',(s.direction?s.browserId:s.id)?.slice(-6)||'',s.lastUsedAt?new Date(s.lastUsedAt).toLocaleString():''].filter(Boolean).join(' · ');
  async function call(op,fields={}){
    const owner=account, turn=generation;
    if(!owner||!usable())throw Error('signed out');
    const response=await fetch('/api/pm/handoff',{method:'POST',headers:{...accountHeaders(),'content-type':'application/json'},body:JSON.stringify({op,...fields}),cache:'no-store',signal:AbortSignal.timeout(8000)});
    if(!response.ok)throw Error('handoff failed');
    const result=await response.json();
    if(turn!==generation||owner!==account||!usable())throw Error('account changed');
    return result;
  }
  function restoreAvailable(){restore.hidden=!read('backup')||!!read('active');restoreReceived.hidden=!read('received')||!!read('active');forgetReceived.hidden=restoreReceived.hidden;resume.hidden=!active()?.claimed||!active()?.text||!!input.value;}
  async function refresh(){
    if(loading||!account)return;
    loading=true;last=Date.now();const owner=account, turn=generation;
    try{
      const response=await fetch('/api/pm/handoff',{headers:accountHeaders(),cache:'no-store',signal:AbortSignal.timeout(8000)});
      if(!response.ok)throw Error();
      const data=await response.json();
      if(turn!==generation||owner!==account||!usable())return;
      const chosen=target.value;
      const blank=document.createElement('option');blank.value='';blank.textContent='请选择接收浏览器';
      target.replaceChildren(blank);
      for(const session of data.sessions){const option=document.createElement('option');option.value=session.id;option.textContent=describe(session);target.append(option);}
      target.value=data.sessions.some(s=>s.id===chosen)?chosen:'';
      list.replaceChildren();
      transfers=data.handoffs;
      const stateLabel={offered:'等待领取',claimed:'已领取',sending:'发送未确认',sent:'已发送'};
      for(const h of data.handoffs){
        const row=document.createElement('section');
        const label=document.createElement('p');
        label.textContent=`${h.direction==='incoming'?'来自':'交给'} ${describe(h)} · ${new Date(h.createdAt).toLocaleString()} · ${stateLabel[h.state]||h.state} · ${new Date(h.expiresAt).toLocaleString()} 到期`;
        row.append(label);
        if(h.direction==='incoming'&&['offered','claimed'].includes(h.state)&&!active()?.claimed){
          const preview=document.createElement('pre');preview.textContent=h.text;row.append(preview);
          row.append(action('接着写',()=>take(h)));
        }
        if(['offered','claimed'].includes(h.state))row.append(action('撤销交接',()=>revoke(h)));
        if(h.state==='sent'&&(h.direction==='outgoing'||!h.peerLive))row.append(action('已核对接收方发送，解除锁定',async()=>{
          if(!confirm('接收方已发送这份交接。解除后仍保留本机原稿；再次发送可能重复。继续？'))return;
          try{await call('acknowledge',{id:h.id});show('已解除锁定，本机原稿仍在。');await refresh();}catch{show('未能解除锁定，请刷新核对。');}
        }));
        if(h.state==='sending')row.append(action('核对发送结果并停止未完成的交接',async()=>{
          if(working||busy||draftPending){show('请先处理未确认的提交。');return;}
          if(!confirm('先核对工单和发送状态。服务端会停止尚未完成的规划；已完成的请求不能放弃。继续？'))return;
          working=true;
          try{
            const result=await call('abandon',{id:h.id});
            if(result.sent)show('已确认发送完成。请核对工单，勿重复提交。');
            else if(active()?.id!==h.id||discardReceived())show('已停止交接，原稿保留。');
            await refresh();
          }catch{show('未能确认结果，请刷新核对工单。');}
          finally{working=false;}
        }));
        list.append(row);
      }
      detach.hidden=!read('active')||(!!active()&&data.handoffs.some(h=>h.id===active().id));
      restoreAvailable();
    }catch{if(turn===generation&&owner===account){list.replaceChildren();target.replaceChildren();show('交接状态暂不可用，原稿仍在。');}}
    finally{if(turn===generation)loading=false;}
  }
  function discardReceived(force=false){
    const received=force||active()?.claimed;
    if(received&&!retaining()){
      show('当前未开启草稿保留，请先保存文字并开启草稿保留后再解除。');
      return false;
    }
    try{const text=received&&(input.value||active()?.text);if(text){sessionStorage.setItem(key('received'),text);if(read('received')!==text)throw Error();}sessionStorage.removeItem(key('active'));}catch{show('无法保存当前文字，请勿放弃。');return false;}
    if(received){input.value='';options=fresh();clearTime();draftReview=null;saveDraft();scopeLabel();draftReviewNotice();controls();}restoreAvailable();return true;
  }
  async function take(h){
    if(working||busy||draftPending||!usable()||globalThis.document.hidden)return;
    if(!retaining()){show('请先开启本次浏览器会话保留草稿，以便保存两份文字。');return;}
    if(typeof composing!=='undefined'&&composing){show('请先完成当前输入。');return;}
    if(read('active')&&(active()?.claimed||active()?.id!==h.id)){show('请先处理之前的交接状态。');return;}
    if(read('received')){show('请先处理已撤销的交接文字，再领取新交接。');return;}
    const old=input.value, owner=account;
    if(read('backup')&&!(active()?.id===h.id&&!active()?.claimed&&read('backup')===old)){show('请先恢复已有本机原稿，再领取新的交接。');return;}
    if(old&&!confirm('本机已有文字。接着写会先保存本机原稿，发送或放弃交接后可恢复。继续？'))return;
    // Verify storage before claiming so existing text survives a reload.
    try{
      if(old&&!read('backup'))sessionStorage.setItem(key('backup'),old);
      sessionStorage.setItem(key('active'),JSON.stringify({id:h.id,text:h.text,claimed:false}));
      if(active()?.id!==h.id||(old&&!read('backup')))throw Error();
    }catch{show('浏览器无法保存本机原稿，未领取。');return;}
    working=true;
    try{
      await call('claim',{id:h.id});
      if(owner!==account)return;
      if(!retaining()||busy||draftPending||(typeof composing!=='undefined'&&composing))throw Error('composer busy');
      // The user can keep typing while claim is in flight. Preserve the
      // latest text, not just the snapshot taken before the network request.
      const latest=input.value;
      if(!old&&latest&&!confirm('本机刚刚输入了文字。先保存这份文字再接着写？'))throw Error('keep local');
      if(latest){sessionStorage.setItem(key('backup'),latest);if(read('backup')!==latest)throw Error();}
      sessionStorage.setItem(key('active'),JSON.stringify({id:h.id,text:h.text,claimed:true}));
      if(typeof draftScopeKey==='function')sessionStorage.removeItem(draftScopeKey());
      input.value=h.text;options=fresh();clearTime();draftReview={legacy:true};saveDraft();scopeLabel();draftReviewNotice();controls();
      show('已接到输入框；尚未发送，请重新核对项目、设备和权限。');
      await refresh();
    }catch{show('领取结果未确认；本机原稿未更改，请刷新后核对。');}
    finally{working=false;}
  }
  async function revoke(h){
    if(working||busy||draftPending)return;
    if(!confirm('撤销后接收方不能再发送该交接；源设备原稿仍保留。继续？'))return;
    if(h.direction==='incoming'&&active()?.claimed&&read('received')){show('请先恢复已保存的交接文字，再撤销。');return;}
    working=true;
    try{await call('revoke',{id:h.id});if(h.direction==='incoming'&&active()?.id===h.id&&!discardReceived()){await refresh();return;}show('已撤销交接。');await refresh();}
    catch{show('未能撤销，可能已进入发送，请刷新核对。');}
    finally{working=false;}
  }
  document.getElementById('pm-handoff-offer').onclick=async()=>{
    if(working||busy||draftPending||read('active')||!usable()||!input.value||!target.value){show('请选择接收浏览器和未发送文字；发送结果未确认时不能交接。');return;}
    const text=input.value, dest=target.value, label=target.selectedOptions[0]?.textContent||'浏览器';
    if(!confirm(`将这份文字以明文暂存于账号云数据库，交给 ${label}，30 分钟后不可领取；到期清理每 15 分钟尝试，故障时可能延迟。可在这里撤销，原稿保留。继续？`))return;
    if(draftPending||busy||text!==input.value)return;
    working=true;
    try{await call('offer',{target:dest,text});show('已交接，原稿仍在；接收方须主动领取。');await refresh();}
    catch{show('交接结果未确认，原稿仍在；请刷新核对。');}
    finally{working=false;}
  };
  panel.ontoggle=()=>{if(panel.open)void refresh();};
  document.getElementById('pm-handoff-refresh').onclick=()=>void refresh();
  input.addEventListener?.('input',()=>{const item=active();if(!retaining()||!item?.claimed)return;try{sessionStorage.setItem(key('active'),JSON.stringify({...item,text:input.value}));}catch{show('无法保存交接中的编辑；当前输入仍保留，请勿关闭页面。');}});
  restore.onclick=()=>{
    const original=read('backup');if(working||busy||draftPending||!original||read('active'))return;
    if(!retaining()){show('请先开启本次浏览器会话保留草稿。');return;}
    if(input.value){show('请先处理当前输入，再恢复本机原稿。');return;}
    input.value=original;options=fresh();clearTime();draftReview={legacy:true};saveDraft();scopeLabel();draftReviewNotice();controls();
    try{
      if(sessionStorage.getItem(draftKey())!==original)throw Error('not saved');
      sessionStorage.removeItem(key('backup'));
    }catch{show('原稿已在输入框中，但保存未确认，仍保留备份。');}
    restoreAvailable();
  };
  forgetReceived.onclick=()=>{if(!confirm('永久删除本机保存的这份交接文字？'))return;try{sessionStorage.removeItem(key('received'));}catch{}restoreAvailable();};
  detach.onclick=()=>{if(working||busy||draftPending||!read('active')||!confirm('交接已失效或状态损坏。当前文字将保留供查看，并从输入框移出；解除后仍应核对另一设备是否已发送。继续？'))return;if(read('received')){show('请先处理之前保存的交接文字。');return;}if(discardReceived(!active()))detach.hidden=true;};
  restoreReceived.onclick=()=>{const text=read('received');if(!text)return;const preview=document.createElement('pre');preview.textContent=text;list.append(preview);show('已撤销的交接仅供查看；请先核对另一设备是否已发送。');};
  resume.onclick=()=>{const item=active();if(working||busy||draftPending||!retaining()||!item?.claimed||!item.text||input.value)return;input.value=item.text;draftReview={legacy:true};options=fresh();clearTime();saveDraft();scopeLabel();draftReviewNotice();controls();restoreAvailable();};
  document.getElementById('pm-handoff-resolve').onclick=async()=>{if(draftPending){show('发送结果尚未核对，请先按提示检查工单。');return;}if(!confirm('请先核对此前所有提交和工单。解除限制不会取消已发送的请求；再次发送可能重复。继续？'))return;try{await call('resolve_submissions');show('已解除此前提交的交接限制。');await refresh();}catch{show('仍有提交正在规划，不能解除。');}};
  function blocked(){
    if(working)return true;
    const item=active();
    if(read('active')&&!item?.claimed)return true;
    if(!transfers||draftPending)return false;
    if(item)return !transfers.some(h=>h.id===item.id&&h.state==='claimed'&&h.direction==='incoming');
    return transfers.some(h=>h.direction==='outgoing'||h.state!=='sent');
  }
  globalThis.pmHandoff={
    reset,
    beforeDisable(){
      if(working){show('请等待本次交接操作完成后再关闭。');return false;}
      if(!read('active')&&!read('received')&&!read('backup'))return true;
      return confirm('关闭后会删除本机交接文字和原稿备份，仅保留交接编号供核对。请先另存需要的文字。继续？');
    },
    clearStoredText(){
      try{
        const item=active();
        if(item)sessionStorage.setItem(key('active'),JSON.stringify({id:item.id,claimed:item.claimed}));
        else if(read('active'))throw Error('invalid transfer');
        sessionStorage.removeItem(key('received'));
        sessionStorage.removeItem(key('backup'));
        restoreAvailable();return true;
      }catch{show('未能清除本机交接备份，请先检查浏览器存储。');return false;}
    },
    busy:blocked,
    requestHeader:()=>active()?.claimed===true?active().id:'',
    submitted(id){
      void call('ack_submission',{request:id}).catch(()=>{});
      try{sessionStorage.removeItem(key('active'));}catch{}
      restoreAvailable();void refresh();
    },
    refreshSoon(){
      if(shownOwner!==account)reset();
      if((panel.open||read('active')||transfers?.length)&&Date.now()-last>15000)void refresh();
    },
  };
})();
