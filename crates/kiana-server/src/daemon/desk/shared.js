// A guest page has no owner client, profile, cookie, referrer or storage.
'use strict';
(() => {
  let token=location.hash.slice(1);
  history.replaceState(null,'',location.pathname);
  const $=id=>document.getElementById(id);
  const node=(tag,text,cls)=>{
    const el=document.createElement(tag);
    if (text!=null) el.textContent=text;
    if (cls) el.className=cls;
    return el;
  };
  const states={running:'进行中',waiting:'待工作台主人处理',paused:'已暂停',completed:'已完成',
    failed:'需要处理',cancelled:'已停止',working:'执行中',queued:'等待',review:'待确认',done:'已完成'};
  const fields=$('fields'), submit=$('submit'), results=$('results');
  let timer, view, sequence=0, pending=false, requestId, lastGoal;
  function end(message) {
    token='';view=null;sequence++;
    clearTimeout(timer);
    for (const id of ['time','material','fields','results','summary','issue']) $(id).replaceChildren();
    for (const id of ['submit','again','fields','leave','issue']) $(id).hidden=true;
    $('title').textContent=message;
    $('kind').textContent='Kiana Work';
  }
  $('leave').onclick=()=>end('已退出协作');
  $('again').onclick=()=>refresh();
  window.addEventListener('pagehide',()=>end('已退出协作'));
  function issue(message) {
    $('issue').hidden=!message;
    $('issue').textContent=message;
  }
  function field(id,name,initial,rows,example='') {
    const box=node('label',null,'wf'), el=node(rows?'textarea':'input');
    el.id=id;
    if (rows) el.rows=rows;
    el.placeholder=example;
    el.value=initial;
    el.autocomplete='off';
    box.append(node('span',name),el);
    fields.append(box);
  }
  function setup(data) {
    const mentor=data.kind==='mentor';
    $('kind').textContent=mentor?'成员带教':'受邀使用流程';
    $('title').textContent=data.title;
    $('summary').textContent=data.label+'，'+(mentor?
      '请完善这位成员的职责和交付标准。建议经工作台主人确认才会生效。':
      '可以发起下列文字工作。目标会提交到对方的 Work 和所选模型。结果由对方选择分享。');
    if (mentor) {
      for (const item of data.knowledge||[]) {
        const detail=node('details',null,'resource');
        detail.append(node('summary',item.name),node('p',item.text,'prose'));
        $('material').append(detail);
      }
      field('duty','职责',data.duty,3);
      field('standard','交付标准',data.standard,3);
      field('name','新增资料名称（可选）','',0,'如，周报示例');
      field('text','新增资料内容（可选）','',4,'只填写可以发送给对方模型的规范或示例');
      submit.textContent='提交带教建议';
    } else {
      const list=node('div',null,'work-actions');
      data.steps.forEach((step,i)=>list.append(node('span',(i+1)+'  '+step,'tag')));
      $('material').append(list);
      field('goal','本次目标','',4,'说明你需要的成果和约束');
      submit.textContent='发起任务';
    }
  }
  function show(data) {
    if (!view) setup(data);
    view=data;
    const mentor=data.kind==='mentor';
    $('time').textContent='约 '+Math.ceil(data.seconds/60)+' 分钟后过期';
    fields.hidden=submit.hidden=data.remaining===0;
    $('again').hidden=mentor;
    results.replaceChildren();
    if (mentor && !data.remaining) {
      fields.replaceChildren();
      results.append(node('h3','已提交建议'),node('p','请等待工作台主人核对。','note'));
      return;
    }
    if (mentor) return;
    results.append(node('p','剩余 '+data.remaining+' 次','note'));
    for (const r of [...data.runs].reverse()) {
      const card=node('article',null,'flow-card');
      const line=node('div',null,'line');
      line.append(node('strong',r.goal),node('span',states[r.status],'tag '+r.status));
      card.append(line);
      for (const [i,phase] of r.phases.entries()) {
        const row=node('div',null,'line');
        row.append(node('p',data.steps[i]),node('small',states[phase]));
        card.append(row);
      }
      if (r.output) card.append(node('h3',r.output.title),node('p',r.output.text,'prose'));
      else if (r.status==='completed') card.append(node('p','等待工作台主人分享交付。','note'));
      results.append(card);
    }
  }
  async function refresh(command) {
    if (!/^[a-f0-9]{64}$/.test(token)) return end('请使用完整的协作邀请打开');
    if (pending) return;
    clearTimeout(timer);
    const id=++sequence;
    const send=async body=>{
      const opts={credentials:'omit',redirect:'error',cache:'no-store',
        signal:AbortSignal.timeout(10000),headers:{Authorization:'Bearer '+token}};
      if (body) {
        opts.method='POST';opts.headers['Content-Type']='application/json';opts.body=JSON.stringify(body);
      }
      const res=await fetch('/api/work/shared',opts);
      if (res.status===401) return end('邀请已结束或失效');
      if (!res.ok) throw new Error(res.status===409?(await res.json()).problem:'暂时无法读取协作页面。');
      return res.json();
    };
    pending=submit.disabled=true;
    if (command) issue('');
    try {
      if (command) {
        if (!await send(command) || id!==sequence) return;
        if (command.action==='start') {
          if ($('goal').value.trim()===command.goal) $('goal').value='';
          requestId=null;
        }
      }
      const data=await send();
      if (id===sequence && data) show(data);
    } catch (error) {
      if (id===sequence) {
        issue(error.message==='Failed to fetch'?'工作台连接中断，请核对任务后再试。':error.message);
        $('again').hidden=false;
      }
    } finally {
      if (id===sequence && token) {
        submit.disabled=pending=false;
        timer=setTimeout(()=>refresh(),document.hidden?15000:view?.kind==='flow'?3500:8000);
      }
    }
  }
  submit.onclick=()=>{
    if (!view || pending || !view.remaining) return;
    if (view.kind==='mentor') {
      const name=$('name').value.trim(),text=$('text').value.trim();
      if (!!name!==!!text) return issue('请一起填写新增资料的名称和内容。');
      return refresh({action:'suggest',lesson:{duty:$('duty').value.trim(),standard:$('standard').value.trim(),
        resource:name?{name,text}:null}});
    }
    const goal=$('goal').value.trim();
    if (!goal) return issue('请填写本次目标。');
    if (!requestId || goal!==lastGoal) {lastGoal=goal;requestId=crypto.randomUUID();}
    return refresh({action:'start',goal,requestId});
  };
  refresh();
})();
