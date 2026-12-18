'use strict';
function workFlows(a) {
  const {s,node,box,btn,glyph,avatar,label,input,select,toggle,uid,clone,heading,team,
    close,modal,confirm,warn,flash,act,saveTeam,go,render,current} = a;
  const checks = text => text.split('\n').map(v=>v.trim()).filter(Boolean);
  const when = f => f.trigger?.kind==='daily' ? '每天 '+f.trigger.at :
    f.trigger?.kind==='accepted' ? f.trigger.project+' 验收通过后' : '手动触发';
  const hint = text => node('p',text,'note');
  const phases = {working:'执行中',queued:'等待',review:'待你确认',project:'项目现场',
    done:'已交付',failed:'需处理',cancelled:'已停止'};
  const name = (team,step) => (team.roles || team.participants || []).find(p=>p.id===step.role)?.name || '选择成员';
  function levels(steps) {
    const rank=new Map();
    for (let i=0;i<steps.length;i++) {
      for (const step of steps) {
        const parents=step.after||[];
        if (!rank.has(step.id) && parents.every(id=>rank.has(id))) {
          rank.set(step.id,1+Math.max(-1,...parents.map(id=>rank.get(id))));
        }
      }
    }
    if (rank.size!==steps.length) return null;
    const cols=[];
    for (const item of steps) (cols[rank.get(item.id)]??=[]).push(item);
    return cols;
  }
  function upstream(f,item) {
    const found=new Set(), queue=[...item.after];
    while (queue.length) {
      const id=queue.pop();
      if (found.has(id)) continue;
      found.add(id);
      queue.push(...(f.steps.find(x=>x.id===id)?.after||[]));
    }
    found.delete(item.id);
    return f.steps.filter(x=>found.has(x.id));
  }
  function svg(name,attrs,text) {
    const el=document.createElementNS('http://www.w3.org/2000/svg',name);
    for (const [key,value] of Object.entries(attrs)) el.setAttribute(key,value);
    if (text!=null) el.textContent=text;
    return el;
  }
  function clip(value,n) {
    const chars=Array.from(value||'');
    return chars.length>n ? chars.slice(0,n-1).join('')+'…' : value;
  }
  function verticalEdges(canvas,f,pos,w,h,width,review) {
    for (const step of f.steps) {
      const end=pos.get(step.id);
      for (const id of step.after) {
        const start=pos.get(id), x=start.x+w/2, y=start.y+h, toX=end.x+w/2, toY=end.y;
        const m=(y+toY)/2;
        const d=toY-y>40 ? 'M'+x+' '+y+' v9 H8 V'+(toY-9)+' H'+toX+' V'+(toY-3):
          'M'+x+' '+y+' C'+x+' '+m+' '+toX+' '+m+' '+toX+' '+(toY-3);
        canvas.append(svg('path',{d,class:'edge'}),svg('path',{d:'M'+(toX-4)+' '+(toY-8)+'l4 6 4-6',class:'edge'}));
      }
    }
    review.forEach((step,i)=>{
      const from=pos.get(step.id),to=pos.get(step.returnTo);
      if (!to) return;
      const at=width+8+i*14, x1=from.x+w*.67,x2=to.x+w*.67;
      canvas.append(svg('path',{class:'edge revise',
        d:'M'+x1+' '+(from.y+h)+' v8 H'+at+' V'+(to.y-8)+' H'+x2+' v7'}),
        svg('text',{class:'revision',transform:'translate('+(at-3)+','+((from.y+to.y+h)/2)+') rotate(90)','text-anchor':'middle'},'退回'));
    });
  }
  // One column per dependency depth. An editable directed graph can be
  // reordered without turning visual order into a hidden dependency.
  function graph(t,f,onStep,small=false,stages=[],selected='') {
    const cols=levels(f.steps);
    if (!cols) return node('p','检测到循环或缺失的前置步骤。请修改依赖。','issue');
    if (!cols.length) return hint('添加第一步，开始连接流程。');
    const vertical=matchMedia('(max-width:620px)').matches, max=Math.max(...cols.map(x=>x.length));
    const {w,h,dx,dy}=vertical?{w:max===1?215:134,h:65,dx:16,dy:32}:
      small?{w:132,h:60,dx:36,dy:14}:{w:168,h:74,dx:46,dy:18};
    const review=f.steps.filter(x=>x.returnTo);
    const width=(vertical?max:cols.length)*(w+dx)-dx+32+(vertical?review.length*14:0);
    const core=(vertical?cols.length:max)*(h+dy)-dy+32;
    const height=core+(vertical?0:review.length*23);
    const canvas=svg('svg',{width,height,viewBox:'0 0 '+width+' '+height,'aria-label':f.name+' 的步骤依赖图'});
    const pos=new Map();
    cols.forEach((col,i)=>col.forEach((step,k)=>{
      const n=k+(max-col.length)/2;
      pos.set(step.id,{x:16+(vertical?n:i)*(w+dx),y:16+(vertical?i:n)*(h+dy)});
    }));
    if (vertical) verticalEdges(canvas,f,pos,w,h,width-review.length*14,review);
    else horizontalEdges(canvas,f,pos,w,h,dx,core,review);
    if (vertical && max<=2 && review.length<=2) canvas.classList.add('fit');
    for (const [i,step] of f.steps.entries()) {
      drawVertex(t,step,i,canvas,pos,w,h,w<150,stages,selected,onStep);
    }
    return box('flow-map',canvas);
  }
  function horizontalEdges(canvas,f,pos,w,h,dx,core,review) {
    for (const step of f.steps) {
      const end=pos.get(step.id);
      for (const id of step.after||[]) {
        const start=pos.get(id);
        const x=start.x+w, y=start.y+h/2, toX=end.x, toY=end.y+h/2;
        const m=(x+toX)/2;
        let d='M'+x+' '+y+' C'+m+' '+y+' '+m+' '+toY+' '+(toX-3)+' '+toY;
        if (toX-x>dx+1) {
          const bridge=8;
          d='M'+x+' '+y+' h12 V'+bridge+' H'+(toX-12)+' V'+toY+' H'+(toX-3);
        }
        canvas.append(svg('path',{d,class:'edge'}),svg('path',{d:'M'+(toX-8)+' '+(toY-4)+'l6 4-6 4',class:'edge'}));
      }
    }
    review.forEach((step,i)=>{
      const from=pos.get(step.id), to=pos.get(step.returnTo);
      if (!to) return;
      const x1=from.x+w+8, x2=to.x-8, bottom=core+12+i*23;
      canvas.append(svg('path',{d:'M'+(from.x+w)+' '+(from.y+h*.72)+' H'+x1+' V'+bottom+' H'+x2+
        ' V'+(to.y+h*.72)+' H'+(to.x-1),class:'edge revise'}),
        svg('text',{x:(x1+x2)/2,y:bottom-6,'text-anchor':'middle',class:'revision'},'退回 '+clip(f.steps.find(x=>x.id===step.returnTo).name,8)));
    });
  }
  function drawVertex(t,step,i,canvas,pos,w,h,small,stages,selected,onStep) {
      const {x,y}=pos.get(step.id);
      const state=stages.find(p=>p.id===step.id);
      const group=svg('g',{transform:'translate('+x+','+y+')',
        class:'vertex '+(state?.phase||'')+(selected===step.id?' picked':'')});
      const who=name(t,step), title=step.name||'未命名步骤';
      const mode=state ? phases[state.phase] : step.project ? step.project : step.review?'确认':step.returnTo?'评审':'';
      group.append(svg('title',{},title+' · '+who+'\n'+step.instruction),
        svg('rect',{x:0,y:0,width:w,height:h,rx:11}),
        svg('text',{x:12,y:small?23:28,class:'v-name'},(i+1)+'  '+clip(title,small?7:10)),
        svg('text',{x:12,y:h-15,class:'v-role'},clip(who,mode?(small?4:5):9)),
        svg('text',{x:w-11,y:h-15,'text-anchor':'end',class:'v-status'},clip(mode,small?5:6)));
      if (onStep) {
        group.setAttribute('role','button');group.setAttribute('tabindex','0');
        group.setAttribute('aria-label','步骤 '+(i+1)+' '+title);
        group.onclick=()=>onStep(step);
        group.onkeydown=e=>{if (e.key==='Enter'||e.key===' ') {e.preventDefault();onStep(step);}};
      }
      canvas.append(group);
  }
  function page() {
    const t=team();
    if (!t) return a.teams.page();
    const body=box('work-page',heading('Agent Flow',t.name+'  /  将常用的分工保存为可重复运行的流程。',
      btn('让助理设计',()=>a.teams.design(false),'light','star'),btn('新建流程',()=>edit(),'primary','plus')));
    if (!t.flows.length) body.append(box('empty-work',node('h3','从一个具体目标开始'),
      hint('给成员分配步骤，标记哪些交付要等你确认。没有前置依赖的步骤会并行执行。'),
      btn('添加第一步',()=>edit(),'light','plus')));
    for (const f of t.flows) {
      const runs=s.data.runs.filter(r=>r.team===t.id && r.flow.id===f.id);
      const warning=s.data.alerts[t.id+'/'+f.id];
      const card=box('flow-card',box('line',node('h3',f.name),node('span',when(f),'tag')),
        node('p',f.goal,'prose'),warning&&node('p',warning,'issue'),graph(t,f,x=>edit(f,x.id)));
      const info=box('work-actions',node('small',f.steps.length+' 步 · 运行 '+runs.length+' 次'));
      if (warning) info.append(btn('重新启用',()=>confirm('重新启用自动触发？',
        box('',node('p',f.name+' · '+when(f)),hint('将使用现有项目和约定。跳过已经发生的触发，不补跑过往任务。'),graph(t,f)),
        '确认启用',()=>act({action:'rearm',team:t.id,flow:f.id})),'light','time'));
      if (runs.length) info.append(btn('最近一次',()=>go('run',runs.at(-1).id),'subtle','time'));
      card.append(box('line',info,box('work-actions',
        a.pmp.packageButton(t,f),btn('编辑流程',()=>edit(f),'light','edit'),btn('运行流程',()=>start(f),'primary','play'))));
      body.append(card);
    }
    return body;
  }
  function start(f,initial) {
    const t=team();
    const {content,foot}=modal('运行流程',true);
    const goal=input(initial||f.goal,'这一次要完成什么？',3);
    const projectSteps=f.steps.filter(x=>x.project);
    content.append(node('h3',f.name),graph(t,f),label('本次目标',goal),
      hint('文字步骤使用当前模型。成员收到分工、自己的资料、直接上游的交付和修订意见。'));
    for (const x of projectSteps) {
      content.append(box('brief-step',node('strong',x.name+' → '+x.project),
        node('p',x.instruction,'prose'),hint('工具上限 · '+t.roles.find(p=>p.id===x.role).tools.join('、')),
        node('p',x.checks.join('\n'),'prose')));
    }
    if (projectSteps.length) content.append(hint('项目会收到本次目标、职责和上游交付摘要。现场确认接单后才执行。'));
    foot.append(btn('取消',close,'subtle'),btn('确认运行',()=>{
      if (projectSteps.length!==f.steps.length && !current().model) return warn('请先配置模型。');
      if (JSON.stringify(t)!==JSON.stringify(team())) return warn('团队配置已更新，请重新核对。');
      return act({action:'start',team:t.id,flow:f.id,goal:goal.value.trim()},id=>go('run',id));
    },'primary','play'));
    goal.focus();
  }
  function edit(original,active) {
    const t=team();
    if (!t.roles.length) return a.teams.editMember();
    const {content,foot}=modal(original?'编辑流程':'创建工作流程',true);
    const f=clone(original || {id:uid('f'),name:'',goal:'',steps:[],trigger:{kind:'manual'}});
    const title=input(f.name,'例如，发布前核对'), goal=input(f.goal,'每次启动时都可以单独调整目标',2);
    const trigger=select([['manual','手动触发'],['daily','每天定时'],['accepted','项目验收通过后']],f.trigger.kind,'触发方式');
    const time=input(f.trigger.at||'09:00');time.type='time';
    const after=select([['','选择已关联项目'],...t.projects.map(p=>[p,p])],f.trigger.project||'','触发项目');
    const timerLabel=label('本机时间',time), projectLabel=label('监听项目',after), note=hint('');
    const sync=()=>{
      timerLabel.hidden=trigger.value!=='daily';projectLabel.hidden=trigger.value!=='accepted';
      note.hidden=trigger.value==='manual';
      note.textContent=trigger.value==='daily'?'仅在本机 Work 运行时检查，每天最多一次。':
        '只响应启用后新验收的普通工单，团队生成的工单不会再次触发流程。';
    };
    trigger.onchange=sync;sync();
    const map=box('map-editor'), list=box('step-list'), detail=box('step-editor');
    const add=()=>{
      if (f.steps.length>=16) return warn('一个流程最多 16 步。');
      const item={id:uid('s'),name:'',role:t.roles[0].id,instruction:'',review:false,project:'',checks:[],returnTo:'',
        after:f.steps.length?[f.steps.at(-1).id]:[]};
      f.steps.push(item);
      pick(item);
    };
    const stepButton=btn('添加步骤',add,'subtle','plus');
    content.append(box('two',label('流程名称',title),label('触发方式',trigger)),timerLabel,projectLabel,note,
      label('默认目标',goal),map,box('section-title',node('h3','分工和依赖'),stepButton),box('editor-layout',list,detail));
    function draw() {
      const scroll=map.querySelector('.flow-map')?.scrollLeft||0;
      map.replaceChildren(graph(t,f,pick,true,[],active));
      if (map.firstChild) map.firstChild.scrollLeft=scroll;
      list.replaceChildren();
      f.steps.forEach((x,i)=>{
        const el=btn('',()=>pick(x),'step-link');
        el.append(node('span',i+1),box('name-stack',node('strong',x.name||'未命名步骤'),node('small',name(t,x))));
        el.setAttribute('aria-pressed',String(x.id===active));
        list.append(el);
      });
    }
    function pick(step) {
      active=step.id;
      detail.replaceChildren();
      const title=input(step.name,'例如，整理需求');
      const person=select(t.roles.map(p=>[p.id,p.name]),step.role,'执行成员');
      const instruction=input(step.instruction,'该成员本步需要交付什么？',3);
      const review=toggle('等待我确认后继续',step.review);
      const project=select([['','文字产物'],...t.projects.map(p=>[p,'项目 · '+p])],step.project,'交付方式');
      const criteria=input(step.checks.join('\n'),'file:README.md exists',3);
      const rule=label('项目验收条件',criteria,'每行一条。可使用 file:、file_written: 和 tests_passed:。');
      const memberInfo=hint('');
      function updateProject() {
        rule.hidden=!project.value;
        const p=t.roles.find(p=>p.id===person.value);
        memberInfo.textContent=project.value ? p?.tools.length ? '项目工具上限 · '+p.tools.join('、') :
          '先在成员能力配置中选择项目工具。' : '仅交付文字。需要现场操作时，先为团队关联项目。';
      }
      function bind(el,field,fn) {
        el.oninput=()=>{step[field]=fn?fn(el):el.value;draw();};
      }
      bind(title,'name');bind(person,'role');bind(review.el,'review',el=>el.checked);
      bind(instruction,'instruction');bind(criteria,'checks',el=>checks(el.value));
      const parents=box('tool-list'), reviewer=box('');
      function updateReview() {
        const candidates=upstream(f,step);
        const to=select([['','普通交付'],...candidates.map(p=>[p.id,'评审，可退回 '+(p.name||'步骤 '+(f.steps.indexOf(p)+1))])],
          step.returnTo,'自动评审');
        to.onchange=()=>{step.returnTo=to.value;draw();};
        reviewer.replaceChildren(label('自动评审',to,'退回会重新安排相关文字步骤，每步最多尝试 5 次。'));
        reviewer.hidden=!candidates.length||!!project.value;
      }
      function prune() {
        for (const x of f.steps) if (!upstream(f,x).some(y=>y.id===x.returnTo)) x.returnTo='';
      }
      for (const x of f.steps.filter(p=>p.id!==step.id)) {
        const {item,el}=toggle((f.steps.indexOf(x)+1)+' · '+(x.name||'未命名'),step.after.includes(x.id));
        el.disabled=!el.checked && upstream(f,x).some(y=>y.id===step.id);
        el.onchange=()=>{
          step.after=el.checked?[...step.after,x.id]:step.after.filter(id=>id!==x.id);
          prune();updateReview();draw();
        };
        parents.append(item);
      }
      person.onchange=()=>{step.role=person.value;updateProject();draw();};
      project.onchange=()=>{
        step.project=project.value;
        if (step.project) step.returnTo='';
        else {step.checks=[];criteria.value='';}
        updateProject();updateReview();draw();
      };
      updateProject();updateReview();
      const remove=btn('移除这步',()=>{
        if (f.steps.some(x=>x.after.includes(step.id))) return warn('请先取消下游对本步骤的依赖。');
        if (f.steps.length===1) return warn('流程至少需要一步。');
        f.steps=f.steps.filter(x=>x.id!==step.id);prune();pick(f.steps[0]);
      },'subtle danger');
      detail.append(box('two',label('步骤名称',title),label('执行成员',person)),
        label('交付要求',instruction),node('strong','前置步骤'),parents,
        hint('不选表示从起点并行。多个前置需要全部交付。'),label('交付方式',project),memberInfo,rule,reviewer,box('line',review.item,remove));
      draw();
    }
    if (original) foot.append(btn('删除流程',()=>confirm('删除流程？','已有任务保留原流程和交付。','确认删除',
      ()=>saveTeam({...t,flows:t.flows.filter(p=>p.id!==f.id)},t),true),'danger left'));
    foot.append(btn('取消',close,'subtle'),btn('保存流程',()=>{
      f.name=title.value.trim();f.goal=goal.value.trim();
      f.trigger={kind:trigger.value};
      if (trigger.value==='daily') f.trigger.at=time.value;
      if (trigger.value==='accepted') f.trigger.project=after.value;
      const flows=original?t.flows.map(x=>x.id===f.id?f:x):[...t.flows,f];
      return saveTeam({...t,flows},t,()=>go('flows'));
    },'primary','check'));
    if (f.steps.length) pick(f.steps.find(x=>x.id===active)||f.steps[0]);else add();
    if (!original) title.focus();
  }
  return {page,start,edit,graph,upstream,when,phases,checks};
}
