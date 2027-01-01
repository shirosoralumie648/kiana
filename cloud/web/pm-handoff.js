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
    list.replaceChildren();target.replaceChildren();labels.delete(status);status.textContent='';detach.hidden=true;
    restoreAvailable();
  }
  const key=(kind,owner=account)=>`kiana.pm.handoff.${owner}.${kind}`;
  const read=(kind)=>{try{return sessionStorage.getItem(key(kind))||'';}catch{return '';}};
  const active=()=>{try{return JSON.parse(read('active')||'null');}catch{return null;}};
  const retaining=()=>typeof draftEnabled!=='function'||draftEnabled();
  // Update only labels we own. Rebuilding the list would lose selection and text previews.
  const labels=new WeakMap();
  function localize(node,render){
    labels.set(node,render);
    node.textContent=render();
  }
  document.addEventListener('console-preferences',()=>{
    for(const node of panel.querySelectorAll('p,button,option')){
      const render=labels.get(node);
      if(render)node.textContent=render();
    }
  });
  const show=(zh,en)=>localize(status,()=>pmText(zh,en));
  function action(zh,en,handler){
    const button=document.createElement('button');
    button.type='button';
    localize(button,()=>pmText(zh,en));
    button.onclick=handler;
    return button;
  }
  const describe=s=>[s.browser||pmText('浏览器','Browser'),s.os||'',(s.direction?s.browserId:s.id)?.slice(-6)||'',s.lastUsedAt?new Date(s.lastUsedAt).toLocaleString():''].filter(Boolean).join(' · ');
  function describeTransfer(h){
    const states={
      offered:pmText('等待领取','Awaiting pickup'),claimed:pmText('已领取','Picked up'),
      sending:pmText('发送未确认','Submission unconfirmed'),sent:pmText('已发送','Sent')
    };
    const direction=h.direction==='incoming'?pmText('来自','From'):pmText('交给','To');
    const created=new Date(h.createdAt).toLocaleString();
    const expires=new Date(h.expiresAt).toLocaleString();
    return [direction+' '+describe(h),created,states[h.state]||h.state,pmText(expires+' 到期','Expires '+expires)].join(' · ');
  }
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
      const blank=document.createElement('option');blank.value='';localize(blank,()=>pmText('请选择接收浏览器','Select a receiving browser'));
      target.replaceChildren(blank);
      for(const session of data.sessions){const option=document.createElement('option');option.value=session.id;localize(option,()=>describe(session));target.append(option);}
      target.value=data.sessions.some(s=>s.id===chosen)?chosen:'';
      list.replaceChildren();
      transfers=data.handoffs;
      for(const h of data.handoffs){
        const row=document.createElement('section');
        const label=document.createElement('p');
        localize(label,()=>describeTransfer(h));
        row.append(label);
        if(h.direction==='incoming'&&['offered','claimed'].includes(h.state)&&!active()?.claimed){
          const preview=document.createElement('pre');preview.textContent=h.text;row.append(preview);
          row.append(action('接着写','Continue writing',()=>take(h)));
        }
        if(['offered','claimed'].includes(h.state))row.append(action('撤销交接','Revoke handoff',()=>revoke(h)));
        if(h.state==='sent'&&(h.direction==='outgoing'||!h.peerLive))row.append(action('已核对接收方发送，解除锁定','I verified the recipient sent it. Unlock',async()=>{
          if(!confirm(pmText('接收方已发送这份交接。解除后仍保留本机原稿；再次发送可能重复。继续？','The recipient sent this draft. Unlocking keeps your original. Sending it again may create a duplicate. Continue?')))return;
          try{await call('acknowledge',{id:h.id});show('已解除锁定，本机原稿仍在。','Unlocked. Your original is still here.');await refresh();}catch{show('未能解除锁定，请刷新核对。','Could not unlock. Refresh to check its status.');}
        }));
        if(h.state==='sending')row.append(action('核对发送结果并停止未完成的交接','Review the result and stop an unfinished handoff',async()=>{
          if(working||busy||draftPending){show('请先处理未确认的提交。','Resolve the unconfirmed submission first.');return;}
          if(!confirm(pmText('先核对工单和发送状态。服务端会停止尚未完成的规划；已完成的请求不能放弃。继续？','Check the tickets and submission status first. The server will stop unfinished planning. Completed requests cannot be withdrawn. Continue?')))return;
          working=true;
          try{
            const result=await call('abandon',{id:h.id});
            if(result.sent)show('已确认发送完成。请核对工单，勿重复提交。','Sent. Check your tickets and avoid submitting again.');
            else if(active()?.id!==h.id||discardReceived())show('已停止交接，原稿保留。','Handoff stopped. Your original is still here.');
            await refresh();
          }catch{show('未能确认结果，请刷新核对工单。','Could not confirm the result. Refresh and check your tickets.');}
          finally{working=false;}
        }));
        list.append(row);
      }
      detach.hidden=!read('active')||(!!active()&&data.handoffs.some(h=>h.id===active().id));
      restoreAvailable();
    }catch{if(turn===generation&&owner===account){list.replaceChildren();target.replaceChildren();show('交接状态暂不可用，原稿仍在。','Handoff status is unavailable. Your original is still here.');}}
    finally{if(turn===generation)loading=false;}
  }
  function discardReceived(force=false){
    const received=force||active()?.claimed;
    if(received&&!retaining()){
      show('当前未开启草稿保留，请先保存文字并开启草稿保留后再解除。','Save a copy of your text and enable draft storage before detaching this handoff.');
      return false;
    }
    try{const text=received&&(input.value||active()?.text);if(text){sessionStorage.setItem(key('received'),text);if(read('received')!==text)throw Error();}sessionStorage.removeItem(key('active'));}catch{show('无法保存当前文字，请勿放弃。','Could not save the text. Keep this page open.');return false;}
    if(received){input.value='';options=fresh();clearTime();draftReview=null;saveDraft();scopeLabel();draftReviewNotice();controls();}restoreAvailable();return true;
  }
  async function take(h){
    if(working||busy||draftPending||!usable()||globalThis.document.hidden)return;
    if(!retaining()){show('请先开启本次浏览器会话保留草稿，以便保存两份文字。','Enable draft storage for this browser session to keep both copies.');return;}
    if(typeof composing!=='undefined'&&composing){show('请先完成当前输入。','Finish typing first.');return;}
    if(read('active')&&(active()?.claimed||active()?.id!==h.id)){show('请先处理之前的交接状态。','Resolve your previous handoff first.');return;}
    if(read('received')){show('请先处理已撤销的交接文字，再领取新交接。','Review the revoked handoff text before picking up another draft.');return;}
    const old=input.value, owner=account;
    if(read('backup')&&!(active()?.id===h.id&&!active()?.claimed&&read('backup')===old)){show('请先恢复已有本机原稿，再领取新的交接。','Restore your local original before picking up another draft.');return;}
    if(old&&!confirm(pmText('本机已有文字。接着写会先保存本机原稿，发送或放弃交接后可恢复。继续？','There is text in the editor. We will save it on this browser before you continue. You can restore it after sending or dropping the handoff. Continue?')))return;
    // Verify storage before claiming so existing text survives a reload.
    try{
      if(old&&!read('backup'))sessionStorage.setItem(key('backup'),old);
      sessionStorage.setItem(key('active'),JSON.stringify({id:h.id,text:h.text,claimed:false}));
      if(active()?.id!==h.id||(old&&!read('backup')))throw Error();
    }catch{show('浏览器无法保存本机原稿，未领取。','This browser could not save your original. The draft was not picked up.');return;}
    working=true;
    try{
      await call('claim',{id:h.id});
      if(owner!==account)return;
      if(!retaining()||busy||draftPending||(typeof composing!=='undefined'&&composing))throw Error('composer busy');
      // The user can keep typing while claim is in flight. Preserve the
      // latest text, not just the snapshot taken before the network request.
      const latest=input.value;
      if(!old&&latest&&!confirm(pmText('本机刚刚输入了文字。先保存这份文字再接着写？','You just entered some text. Save it locally before continuing with this draft?')))throw Error('keep local');
      if(latest){sessionStorage.setItem(key('backup'),latest);if(read('backup')!==latest)throw Error();}
      sessionStorage.setItem(key('active'),JSON.stringify({id:h.id,text:h.text,claimed:true}));
      if(typeof draftScopeKey==='function')sessionStorage.removeItem(draftScopeKey());
      input.value=h.text;options=fresh();clearTime();draftReview={legacy:true};saveDraft();scopeLabel();draftReviewNotice();controls();
      show('已接到输入框；尚未发送，请重新核对项目、设备和权限。','Draft loaded. Nothing has been sent. Review the project, device and permissions.');
      await refresh();
    }catch{show('领取结果未确认；本机原稿未更改，请刷新后核对。','Could not confirm pickup. Your local original is unchanged. Refresh to check.');}
    finally{working=false;}
  }
  async function revoke(h){
    if(working||busy||draftPending)return;
    if(!confirm(pmText('撤销后接收方不能再发送该交接；源设备原稿仍保留。继续？','Revoking prevents the recipient from sending this handoff. The original stays on the source device. Continue?')))return;
    if(h.direction==='incoming'&&active()?.claimed&&read('received')){show('请先恢复已保存的交接文字，再撤销。','Restore the saved handoff text before revoking.');return;}
    working=true;
    try{await call('revoke',{id:h.id});if(h.direction==='incoming'&&active()?.id===h.id&&!discardReceived()){await refresh();return;}show('已撤销交接。','Handoff revoked.');await refresh();}
    catch{show('未能撤销，可能已进入发送，请刷新核对。','Could not revoke. Sending may have started. Refresh to check.');}
    finally{working=false;}
  }
  document.getElementById('pm-handoff-offer').onclick=async()=>{
    if(working||busy||draftPending||read('active')||!usable()||!input.value||!target.value){show('请选择接收浏览器和未发送文字；发送结果未确认时不能交接。','Select a receiving browser and enter unsent text. Resolve any unconfirmed submissions first.');return;}
    const text=input.value, dest=target.value, label=target.selectedOptions[0]?.textContent||pmText('浏览器','Browser');
    if(!confirm(pmText(
      `将这份文字以明文暂存于账号云数据库，交给 ${label}，30 分钟后不可领取；到期清理每 15 分钟尝试，故障时可能延迟。可在这里撤销，原稿保留。继续？`,
      `Store this draft temporarily as plain text in your account’s cloud database for ${label}? Pickup expires after 30 minutes. Cleanup runs every 15 minutes and may be delayed by service errors. You can revoke the handoff here. Your original stays on this browser.`
    )))return;
    if(draftPending||busy||text!==input.value)return;
    working=true;
    try{await call('offer',{target:dest,text});show('已交接，原稿仍在；接收方须主动领取。','Draft offered. Your original is still here. The recipient must choose to pick it up.');await refresh();}
    catch{show('交接结果未确认，原稿仍在；请刷新核对。','Handoff unconfirmed. Your original is still here. Refresh to check.');}
    finally{working=false;}
  };
  panel.ontoggle=()=>{if(panel.open)void refresh();};
  document.getElementById('pm-handoff-refresh').onclick=()=>void refresh();
  input.addEventListener?.('input',()=>{
    const item=active();
    if(!retaining()||!item?.claimed)return;
    try{sessionStorage.setItem(key('active'),JSON.stringify({...item,text:input.value}));}catch{
      show('无法保存交接中的编辑；当前输入仍保留，请勿关闭页面。','Could not save your changes. Your text is still in the editor. Keep this page open.');
    }
  });
  restore.onclick=()=>{
    const original=read('backup');if(working||busy||draftPending||!original||read('active'))return;
    if(!retaining()){show('请先开启本次浏览器会话保留草稿。','Enable draft storage for this browser session first.');return;}
    if(input.value){show('请先处理当前输入，再恢复本机原稿。','Finish or clear your current input before restoring the local original.');return;}
    input.value=original;options=fresh();clearTime();draftReview={legacy:true};saveDraft();scopeLabel();draftReviewNotice();controls();
    try{
      if(sessionStorage.getItem(draftKey())!==original)throw Error('not saved');
      sessionStorage.removeItem(key('backup'));
    }catch{show('原稿已在输入框中，但保存未确认，仍保留备份。','The original is in the editor. The backup remains until saving is confirmed.');}
    restoreAvailable();
  };
  forgetReceived.onclick=()=>{
    if(!confirm(pmText('永久删除本机保存的这份交接文字？','Permanently delete the handoff text saved on this browser?')))return;
    try{sessionStorage.removeItem(key('received'));}catch{}
    restoreAvailable();
  };
  detach.onclick=()=>{
    if(working||busy||draftPending||!read('active'))return;
    if(!confirm(pmText(
      '交接已失效或状态损坏。当前文字将保留供查看，并从输入框移出；解除后仍应核对另一设备是否已发送。继续？',
      'This handoff is invalid. We will move the text from the editor to a view-only copy. After detaching, check whether the other device already sent it. Continue?'
    )))return;
    if(read('received')){show('请先处理之前保存的交接文字。','Review the previously saved handoff text first.');return;}
    if(discardReceived(!active()))detach.hidden=true;
  };
  restoreReceived.onclick=()=>{
    const text=read('received');
    if(!text)return;
    const preview=document.createElement('pre');
    preview.textContent=text;
    list.append(preview);
    show('已撤销的交接仅供查看；请先核对另一设备是否已发送。','This revoked handoff is view-only. Check whether the other device already sent it.');
  };
  resume.onclick=()=>{const item=active();if(working||busy||draftPending||!retaining()||!item?.claimed||!item.text||input.value)return;input.value=item.text;draftReview={legacy:true};options=fresh();clearTime();saveDraft();scopeLabel();draftReviewNotice();controls();restoreAvailable();};
  document.getElementById('pm-handoff-resolve').onclick=async()=>{
    if(draftPending){show('发送结果尚未核对，请先按提示检查工单。','Submission unconfirmed. Follow the instructions to check your tickets first.');return;}
    if(!confirm(pmText(
      '请先核对此前所有提交和工单。解除限制不会取消已发送的请求；再次发送可能重复。继续？',
      'Review all previous submissions and tickets. Unlocking will not cancel requests already sent. Sending again may create duplicates. Continue?'
    )))return;
    try{
      await call('resolve_submissions');
      show('已解除此前提交的交接限制。','Previous submissions no longer block handoffs.');
      await refresh();
    }catch{
      show('仍有提交正在规划，不能解除。','Planning is still in progress. Try unlocking later.');
    }
  };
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
      if(working){show('请等待本次交接操作完成后再关闭。','Wait for this handoff operation to finish before turning off draft storage.');return false;}
      if(!read('active')&&!read('received')&&!read('backup'))return true;
      return confirm(pmText(
        '关闭后会删除本机交接文字和原稿备份，仅保留交接编号供核对。请先另存需要的文字。继续？',
        'Turning this off deletes local handoff text and backups of your original. Only the handoff ID remains for verification. Save any text you need elsewhere first. Continue?'
      ));
    },
    clearStoredText(){
      try{
        const item=active();
        if(item)sessionStorage.setItem(key('active'),JSON.stringify({id:item.id,claimed:item.claimed}));
        else if(read('active'))throw Error('invalid transfer');
        sessionStorage.removeItem(key('received'));
        sessionStorage.removeItem(key('backup'));
        restoreAvailable();return true;
      }catch{show('未能清除本机交接备份，请先检查浏览器存储。','Could not clear local handoff backups. Check browser storage.');return false;}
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
