// One-time hint before the first dispatch when no planning model is in effect.
'use strict';
(function(){
  const PREFIX='pm-planner-hint:';
  let account='';
  const element=()=>document.getElementById('pm-planner-hint');
  const seen=()=>{try{return localStorage.getItem(PREFIX+account)==='1';}catch{return false;}};
  const mark=()=>{try{localStorage.setItem(PREFIX+account,'1');return true;}catch{return false;}};
  const hide=()=>{const el=element();if(el)el.hidden=true;};
  function sync(snapshot,owner){
    account=owner||'';
    const el=element();if(!el)return;
    const dispatched=(snapshot?.conversation||[]).some(message=>message.role==='user');
    el.hidden=!account||snapshot?.plannerAvailable!==false||dispatched||seen();
  }
  function dismiss(){
    if(account&&!mark()){
      const note=document.getElementById('pm-planner-hint-save');
      if(note)note.hidden=false;
      return;
    }
    hide();
  }
  function modeText(snapshot,text){
    if(snapshot?.plannerAvailable===true&&snapshot.effectiveModel)
      return text('管家 · ','Assistant · ')+snapshot.effectiveModel;
    if(snapshot?.plannerAvailable===false)
      return text('任务由你授权的设备执行','Work runs on your authorized devices');
    return snapshot?.preferences?.model
      ?text('管家 · ','Assistant · ')+snapshot.preferences.model
      :text('任务由你授权的设备执行','Work runs on your authorized devices');
  }
  window.pmPlannerHint={sync,dismiss,modeText};
  document.getElementById('pm-planner-hint-settings')?.addEventListener('click',()=>{dismiss();document.getElementById('settings')?.click();});
  document.getElementById('pm-planner-hint-models')?.addEventListener('click',dismiss);
  document.getElementById('pm-planner-hint-dismiss')?.addEventListener('click',dismiss);
  document.getElementById('composer')?.addEventListener('submit',(event)=>{
    const input=event?.target?.querySelector?.('textarea');
    if(input&&!input.value.trim())return;
    dismiss();
  });
})();
