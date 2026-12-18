'use strict';
function workTasks(a) {
  const {s,node,box,btn,glyph,avatar,label,input,select,toggle,date,heading,team,close,modal,
    confirm,warn,flash,saveFile,act,go,render,current,ticket} = a;
  const groups=[['open','进行中'],['review','待处理'],['done','已完成'],['closed','已停止']];
  const statuses={running:'进行中',waiting:'等待中',completed:'已完成',failed:'需处理',cancelled:'已停止',paused:'已暂停'};
  const state = (label,code) => node('span',label,'tag '+code);
  const hint = text => node('p',text,'note');
  const stage = (r,i) => r.stages[i];
  const person = (r,i) => r.participants.find(p=>p.id===r.flow.steps[i].role);
  const delivery = p => p.deliveries.findLast(d=>!d.superseded && d.attempt===p.attempt);
  const doc = (r,i,d) => ({run:r,index:i,d,title:r.flow.steps[i].name,content:d.edited??d.text});
  const match = text => !s.search || text.toLowerCase().includes(s.search.trim().toLowerCase());
  function search(placeholder,draw) {
    const el=input(s.search,placeholder);
    el.type='search';el.setAttribute('aria-label',placeholder);
    el.oninput=()=>{s.search=el.value;draw();};
    el.dataset.persist='search';
    return box('finder',a.icon('search'),el);
  }
  function tasks() {
    const items=[];
    for (const r of s.data.runs) {
      const done=r.stages.filter(p=>p.phase==='done').length;
      const active=r.stages.find(p=>p.phase==='failed') || r.stages.find(p=>p.phase==='review') ||
        r.stages.find(p=>p.phase==='working') || r.stages.find(p=>p.phase==='project') || r.stages.find(p=>p.phase==='queued');
      const i=r.stages.indexOf(active);
      const bucket=r.status==='cancelled'?'closed':r.status==='completed'?'done':
        r.stages.some(p=>['review','failed'].includes(p.phase)) || r.status==='paused' ? 'review' : 'open';
      const summary=active ? r.flow.steps[i].name+' · '+(active.problem || a.flows.phases[active.phase]) : r.flow.name;
      items.push({id:r.id,title:r.goal,group:r.teamName,team:r.team,flow:r.flow.name,summary,progress:[done,r.stages.length],
        at:r.updated,owner:i>=0?person(r,i):r.participants.at(-1),members:r.participants,
        status:r.status,bucket,open:()=>go('run',r.id)});
    }
    for (const row of current().portfolio.tickets) {
      if (row.assignment && s.data.runs.some(r=>r.id===row.assignment.run)) continue;
      const bucket=row.outdated||['needs_review','failed'].includes(row.state)?'review':
        row.state==='accepted'?'done':row.state==='cancelled'?'closed':'open';
      items.push({id:row.id,title:row.objective,group:row.project,team:'project',flow:'项目委托',
        summary:row.delivery,at:row.updatedAtMs,bucket,status:row.state,open:()=>ticket(row.id)});
    }
    return items.sort((a,b)=>b.at-a.at);
  }
  function controls(list) {
    const projects=select([['','全部团队与项目'],...s.data.teams.map(t=>[t.id,t.name]),['project','独立项目委托']],s.scope,'团队筛选');
    const who=select([['','全部成员'],...new Map(list.flatMap(row=>(row.members||[]).map(p=>[row.team+'/'+p.id,p.name]))).entries()],s.owner,'成员筛选');
    const by=select([['','所有状态'],...groups],s.filter,'状态筛选');
    projects.onchange=()=>{s.scope=projects.value;s.owner='';render();};
    who.onchange=()=>{s.owner=who.value;render();};
    by.onchange=()=>{s.filter=by.value;render();};
    return box('work-actions',projects,who,by);
  }
  function card(row,mode) {
    const b=btn('',row.open,mode==='list'?'list-row':'task-card');
    const tags=box('line',node('small',row.group),node('small',date(row.at)));
    const title=node('strong',row.title,'clamp');
    const person=box('row-owner',avatar(row.owner),node('span',row.owner?.name||'项目经理'));
    const info=box('summary',node('span',row.flow),hint(row.summary));
    if (mode==='list') {
      b.append(box('name-stack',title,node('small',row.group+' · '+date(row.at))),info,person,
        state(groups.find(g=>g[0]===row.bucket)[1],row.bucket));
    } else {
      b.append(tags,title,info);
      const bottom=box('line',person);
      if (row.progress) {
        const progress=node('progress');progress.max=row.progress[1];progress.value=row.progress[0];
        progress.setAttribute('aria-label','已交付步骤');
        bottom.append(box('bar',progress,node('small',row.progress.join('/'))));
      }
      b.append(bottom);
    }
    return b;
  }
  function page() {
    const all=tasks();
    const header=heading('任务总览','团队任务与独立项目委托',btn('分工与阻塞',()=>go('owners'),'subtle','flows'),btn('单次委派',()=>a.teams.assign(),'light','send'),
      btn('选择流程',()=>go('flows'),'primary','play'));
    const result=box('task-results');
    function draw() {
      const list=all.filter(x=>(!s.scope||s.scope===x.team) && (!s.filter||x.bucket===s.filter) &&
        (!s.owner || x.members?.some(p=>x.team+'/'+p.id===s.owner)) &&
        match([x.id,x.title,x.group,x.flow,x.summary,x.owner?.name].join(' ')));
      result.replaceChildren();
      if (!list.length) {
        result.append(box('empty-work',a.icon('tasks'),node('h3',all.length?'没有匹配的任务':'还没有任务'),
          hint(all.length?'换个搜索词或调整筛选条件。':'选择成员直接分配一项工作，或启动一个可复用的流程。'),
          all.length ? btn('重置筛选',()=>go('tasks'),'light') :
            btn(team()?'打开工作流程':'组建团队',()=>team()?go('flows'):a.teams.create(),'light','plus')));
        return;
      }
      if (s.mode==='list') {
        result.append(...list.map(row=>card(row,s.mode)));
      } else {
        const columns=box('kanban');
        for (const [id,title] of groups) {
          const rows=list.filter(x=>x.bucket===id);
          if (s.filter && s.filter!==id || id==='closed'&&!rows.length) continue;
          const lane=box('lane '+id,box('lane-title',node('span','','dot'),node('strong',title),node('small',rows.length)));
          for (const row of rows) lane.append(card(row,s.mode));
          if (!rows.length) lane.append(hint('暂无任务'));
          columns.append(lane);
        }
        result.append(columns);
      }
    }
    const modes=box('switcher');
    for (const [key,title,symbol] of [['board','看板','tasks'],['list','列表','list']]) {
      const b=btn(title,()=>{s.mode=key;render();},'subtle',symbol);
      b.setAttribute('aria-pressed',String(key===s.mode));modes.append(b);
    }
    const bar=box('tool-row',modes,search('搜索任务',draw),controls(all));
    draw();
    return box('work-page board-page',header,bar,result);
  }

  function inputChecks(r,x) {
    const checks=r.inputChecks?.[x.id];
    if (!Array.isArray(checks) || !checks.length) return null;
    return box('input-checks',node('strong','验收清单'),
      ...checks.map(item=>node('p','• '+item,'prose')));
  }
  function review(r,i,edit) {
    const x=r.flow.steps[i], st=stage(r,i), d=delivery(st);
    const {content,foot}=modal(edit?'编辑并确认':'退回修改',true);
    content.append(node('h3',x.name+'  ·  第 '+st.attempt+' 版'));
    const checks=inputChecks(r,x);
    if (checks) content.append(checks);
    const revised=input(d?.decision==='revise'?'':d?.edited||d?.text||'','确认后交给下游的文字',10);
    const target=select([[x.id,'当前步骤 · '+x.name],...a.flows.upstream(r.flow,x).map(p=>[p.id,p.name])],x.returnTo||x.id,'退回对象');
    const feedback=input(d?.decision==='revise'?d.text:'','指出需要修改的内容、依据和希望的结果',4);
    if (edit) {
      content.append(label('确认稿',revised,'原稿会保留在产物空间。下游将收到你编辑后的版本。'));
    } else {
      content.append(label('退回给',target),label('修改意见',feedback),
        hint('只重跑选中步骤和依赖它的下游。已通过的分支会保留，已接单的项目需要先到现场处理。'));
    }
    foot.append(btn('取消',close,'subtle'),btn(edit?'保存并通过':'确认退回',()=>{
      const cmd={action:'review',run:r.id,step:x.id,approve:edit};
      if (edit) cmd.edited=revised.value;
      else {cmd.target=target.value;cmd.feedback=feedback.value.trim();}
      return act(cmd);
    },'primary'));
  }
  function retry(r,i) {
    const {content,foot}=modal('重试步骤');
    const feedback=input('','可选，补充上次失败时缺少的信息',3);
    content.append(node('p',stage(r,i).problem,'issue'),label('补充说明',feedback),
      hint(r.flow.steps[i].project?'重试会生成新的派工，请先核对原工单与项目现场。':'将用当前模型重新处理这一步。'));
    foot.append(btn('取消',close,'subtle'),btn('重试',()=>act({action:'retry',run:r.id,step:stage(r,i).id,feedback:feedback.value.trim()}),'primary'));
  }
  function stepCard(r,x,i) {
    const p=stage(r,i),who=person(r,i),d=delivery(p);
    const header=box('line',box('who',avatar(who),box('name-stack',node('strong',(i+1)+' · '+x.name),node('small',who?.name))),
      state(a.flows.phases[p.phase],p.phase));
    const card=box('stage',header,node('p',x.instruction,'prose'),inputChecks(r,x));
    card.id='step-'+x.id;
    if (p.feedback) card.append(box('feedback',node('strong','修改意见'),node('p',p.feedback,'prose')));
    if (p.problem) card.append(node('p',p.problem,p.phase==='failed'?'issue':'note'));
    if (x.project) {
      card.append(hint('项目 '+x.project+'  ·  '+x.checks.join(' / ')));
      if (p.ticket) card.append(btn('打开项目工单',()=>ticket(p.ticket),'light','projects'));
    }
    if (d) {
      const preview=btn('',()=>read(doc(r,i,d)),'preview');
      const summary=[d.ticket?'验收回执':d.decision==='revise'?'评审意见':'文字产物','v'+d.attempt,date(d.at),d.tokens+' tokens'];
      preview.append(box('line',node('small',summary.join(' · ')),a.icon('arrow')),
        node('div',d.edited??d.text,'prose clamp'));
      card.append(preview);
    }
    const actions=box('work-actions');
    if (p.phase==='review') {
      if (d.decision==='revise') card.append(hint('评审要求修改。请退回，或手动填写最终稿。'));
      else actions.append(btn('确认通过',()=>confirm('确认这版交付？',box('',inputChecks(r,x),node('p',d.edited??d.text,'prose'),
        hint('确认此版本后，符合条件的下游步骤将继续。')),'确认并继续',
        ()=>act({action:'review',run:r.id,step:x.id,approve:true})),'primary','check'));
      if (!x.project) actions.append(btn('编辑后通过',()=>review(r,i,true),'light','edit'));
      actions.append(btn('退回修改',()=>review(r,i,false),'subtle'));
    }
    if (p.phase==='failed' && p.attempt<5) actions.append(btn('重试步骤',()=>retry(r,i),'light'));
    if (p.deliveries.length>1) actions.append(btn('历史版本',()=>versions(r,i),'subtle','time'));
    if (s.data.teams.some(t=>t.id===r.team)) {
      actions.append(btn('Sub-PM 简报',()=>a.pmp.report(r,x),'subtle','book'));
    }
    if (actions.childElementCount) card.append(actions);
    return card;
  }
  function run() {
    const r=s.data.runs.find(r=>r.id===s.run);
    if (!r) return box('work-page',heading('任务记录不可用','这项任务可能已经删除。',btn('返回总览',()=>go('tasks'),'light','back')));
    const stop=['cancelled','completed'].includes(r.status);
    const actions=box('work-actions');
    if (!stop) {
      actions.append(btn(r.paused?'继续安排':'暂停安排',()=>act({action:'pause',run:r.id,paused:!r.paused}),'light'),
        btn('停止任务',()=>confirm('停止这项任务？','将停止后续步骤并取消尚未接单的委托。已经接单的工作须到项目现场停止。','确认停止',
          ()=>act({action:'cancel',run:r.id}),true),'danger'));
    } else {
      actions.append(btn('导出任务',()=>exportRun(r),'light','download'),
        btn('删除',()=>confirm('删除任务和产物？','该任务的文字版本会移除。其他任务已引用的副本和项目验收账本会保留。','确认删除',
          ()=>act({action:'delete_run',run:r.id},()=>go('tasks')),true),'danger'));
    }
    const title=box('work-heading',box('',box('line',btn('任务总览',()=>go('tasks'),'subtle','back'),state(statuses[r.status],r.status)),
      node('h2',r.goal,'prose'),hint(r.teamName+' · '+r.flow.name+' · '+r.origin+' · '+date(r.created))),actions);
    const list=box('steps');
    const graph=a.flows.graph(r,r.flow,x=>{
      const item=document.getElementById('step-'+x.id);
      item?.scrollIntoView({block:'center',behavior:'smooth'});
      item?.classList.add('focus-step');
      setTimeout(()=>item?.classList.remove('focus-step'),1100);
    },false,r.stages);
    for (const [i,x] of r.flow.steps.entries()) list.append(stepCard(r,x,i));
    const time=box('activity',node('h3','工作动态'));
    for (const e of r.events.toReversed()) {
      const name=r.flow.steps.find(x=>x.id===e.step)?.name||'';
      time.append(box('event',node('small',date(e.at)+' · '+name),node('p',e.note,'prose')));
    }
    const tokens=r.stages.flatMap(p=>p.deliveries).reduce((n,d)=>n+d.tokens,0);
    const info=box('line',hint(r.stages.filter(x=>x.phase==='done').length+' / '+r.stages.length+' 步已交付'),
      hint('已记录 '+tokens.toLocaleString()+' tokens'));
    if (r.source) {
      const ref=r.source;
      info.append(btn('查看引用',()=>{
        const {content,foot}=modal('引用的产物',true);
        content.append(node('h3',ref.title+' · '+ref.author+' · v'+ref.attempt),node('div',ref.text,'prose paper'));
        if (s.data.runs.some(x=>x.id===ref.run)) {
          foot.append(btn('查看原任务',()=>{close();go('run',ref.run);},'light'));
        }
        foot.append(btn('完成',close,'primary'));
      },'light','book'));
    }
    return box('work-page run-page',title,r.paused&&hint('暂停期间不安排新步骤。已启动的工作仍会完成。'),info,graph,
      box('run-layout',list,time));
  }
  function artifacts() {
    const rows=[];
    for (const r of s.data.runs) {
      if (s.team && s.team!==r.team) continue;
      r.stages.forEach((p,i)=>p.deliveries.forEach(d=>rows.push(doc(r,i,d))));
    }
    return rows.sort((a,b)=>b.d.at-a.d.at);
  }
  function read(row) {
    const {content,foot}=modal(row.title,true);
    const {run:r,index,d}=row;
    content.append(box('line',hint(r.teamName+' · '+d.author+' · v'+d.attempt+' · '+date(d.at)),
      d.superseded&&state('历史版本','closed')),node('p',r.goal,'prose'));
    if (d.edited!=null) content.append(node('h3','确认稿'));
    content.append(node('div',row.content,'prose paper'));
    if (d.edited!=null) content.append(node('h3','成员原稿'),node('div',d.text,'prose paper'));
    foot.append(btn('所属任务',()=>{close();go('run',r.id);},'subtle left','tasks'));
    if (stage(r,index).deliveries.length>1) foot.append(btn('版本记录',()=>versions(r,index),'light','time'));
    if (d.ticket) foot.append(btn('查看工单',()=>{close();ticket(d.ticket);},'light','projects'));
    if (r.status==='completed' && !d.superseded && s.data.teams.some(t=>t.id===r.team && t.roles.length)) {
      foot.append(btn('用产物继续',()=>followUp(row),'light','flow'));
    }
    foot.append(btn('下载 Markdown',()=>saveFile(row.title+'-v'+d.attempt+'.md',row.content),'primary','download'));
  }
  function followUp(row) {
    const {run:r,index,d}=row;
    const t=s.data.teams.find(t=>t.id===r.team);
    if (!t) return warn('团队已移除。');
    const {content,foot}=modal('用产物继续');
    const targets=[
      ...t.roles.map(role=>['role/'+role.id,'成员 · '+role.name]),
      ...t.flows.filter(f=>f.steps.every(p=>!p.project)).map(f=>['flow/'+f.id,'流程 · '+f.name]),
    ];
    const target=select(targets,null,'交给');
    const goal=input('','例如，把这份日程整理成一条发给同行人的短信。',4);
    const detail=node('small');
    function describe() {
      detail.textContent=target.value.startsWith('role/')?'成员完成后，由你确认。':'所选流程的所有起点都会收到副本，沿用流程的审核规则。';
    }
    target.onchange=describe;
    describe();
    content.append(node('h3',row.title+' · '+d.author+' · v'+d.attempt),node('div',row.content,'prose paper clamp'),
      label('交给',target),detail,label('后续目标',goal),
      hint('只复制当前交付稿。删除原任务不会删除这份副本。'));
    foot.append(btn('返回',()=>read(row),'subtle'),btn('创建后续任务',()=>{
      if (!current().model) return warn('请先选择模型。');
      if (!goal.value.trim()) return warn('请写明后续目标。');
      const [field,id]=target.value.split('/');
      return act({action:'follow_up',run:r.id,step:r.stages[index].id,attempt:d.attempt,[field]:id,goal:goal.value.trim()},key=>go('run',key));
    },'primary'));
  }
  function versions(r,i) {
    const {content,foot}=modal('版本记录');
    for (const d of stage(r,i).deliveries.toReversed()) {
      const row=doc(r,i,d);
      const b=btn('',()=>read(row),'preview');
      b.append(node('strong','v'+d.attempt+' · '+d.author+(d.superseded?' · 已替换':'')),
        hint(date(d.at)),node('div',row.content,'prose clamp'));
      content.append(b);
    }
    foot.append(btn('完成',close,'primary'));
  }
  function exportRun(r) {
    let data='# '+r.goal+'\n\n'+r.teamName+' · '+r.flow.name+' · '+statuses[r.status]+'\n';
    if (r.source) {
      const x=r.source;
      data+='\n## 引用 · '+x.title+' · '+x.author+' · v'+x.attempt+'\n\n'+x.text+'\n';
    }
    for (const [i,stage] of r.stages.entries()) {
      data+='\n## '+r.flow.steps[i].name+'\n';
      for (const d of stage.deliveries) {
        data+='\n### '+d.author+' · v'+d.attempt+(d.superseded?' · 已替换':'')+'\n\n'+d.text+'\n';
        if (d.edited) data+='\n### 确认稿\n\n'+d.edited+'\n';
      }
    }
    data+='\n## 工作动态\n\n'+r.events.map(e=>'- '+date(e.at)+' '+e.note).join('\n');
    saveFile(r.teamName+'-'+r.id+'.md',data);
  }
  function files() {
    const list=artifacts();
    const header=heading('产物空间',(team()?.name||'全部团队')+'  /  文字稿、修订版本和项目验收回执');
    const docs=box('artifacts');
    const filter=select([['current','当前版本'],['all','全部版本'],['text','文字产物'],['project','项目回执']],s.version,'产物类型');
    filter.onchange=()=>{s.version=filter.value;draw();};
    function draw() {
      docs.replaceChildren();
      for (const row of list) {
        if (s.version!=='all' && row.d.superseded || s.version==='text' && row.d.ticket ||
          s.version==='project'&&!row.d.ticket || !match([row.title,row.run.goal,row.content,row.d.author].join(' '))) continue;
        const b=btn('',()=>read(row),'file-card');
        b.append(box('line',a.icon(row.d.ticket?'projects':'files'),node('small',(row.d.superseded?'旧版 ':'')+'v'+row.d.attempt)),
          node('strong',row.title),node('p',row.run.goal,'clamp'),node('div',row.content,'paper clamp'),
          box('line',node('small',row.d.author),node('small',date(row.d.at))));
        docs.append(b);
      }
      if (!docs.childElementCount) docs.append(box('empty-work',a.icon('files'),node('h3',list.length?'未找到匹配的产物':'还没有交付'),
        hint('任务交付后，这里会保留每一版文字稿和项目验收记录。')));
    }
    s.search=s.fileSearch||'';
    const key=search('搜索任务、作者或内容',()=>{s.fileSearch=s.search;draw();});
    draw();
    return box('work-page',header,box('tool-row',key,filter),docs);
  }
  return {page,run,files,artifacts,read};
}
