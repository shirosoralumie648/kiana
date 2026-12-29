// Targeted Work planning. A suggestion is a saved draft until the owner
// reviews it. The host supplies the graph, allowed packages and live duties.
'use strict';
function workPmp(a) {
  const {s,$,node,box,btn,glyph,label,input,select,heading,team,modal,close,warn,act,go,render,current,ticket}=a;
  const hint=text=>node('p',text,'note');

  function create(text='') {
    close();
    s.staff={team:'',scope:{kind:'create'}};
    go('staff');
    if (text) a.teams.send(text);
    else $('#member-input')?.focus();
  }

  function thread() {
    const {team:group,scope}=s.staff;
    const key=JSON.stringify(['staff',group,scope.kind,scope.flow,scope.step,scope.run]);
    const turns=s.data.turns.filter(t=>t.team===group && t.planning?.kind===scope.kind &&
      t.planning.flow===scope.flow && t.planning.step===scope.step && t.planning.run===scope.run);
    return {group,roleId:'pm',configure:true,key,turns};
  }

  function command(text) {
    const {team:group,scope,base}=s.staff;
    if (scope.kind==='package' && JSON.stringify(team())!==base) {
      warn('团队配置已变更，请返回流程重新选择工作包。');
      return null;
    }
    return {action:'staff',team:group,scope,input:text};
  }

  function packageButton(t,f) {
    const choices=s.data.staffable?.find(row=>row.team===t.id && row.flow===f.id);
    if (!choices) return null;
    return btn('Sub-PM 分工',()=>{
      const {content,foot}=modal('给工作包增加同级分工');
      const options=f.steps.filter(x=>choices.steps.includes(x.id));
      const owner=x=>t.roles.find(p=>p.id===x.role).name;
      const pick=select(options.map(x=>[x.id,x.name+' · '+owner(x)]),null,'工作包');
      const info=box('brief-step');
      pick.onchange=()=>{
        const step=options.find(x=>x.id===pick.value);
        const deps=step.after.map(id=>f.steps.find(x=>x.id===id)?.name).join('、');
        info.replaceChildren(node('strong',step.name),node('p',step.instruction,'prose'),
          hint('当前前置交付 · '+(deps||'直接使用任务目标和引用')));
      };
      pick.onchange();
      content.append(hint(t.name+' / '+f.name),label('选择工作包',pick),info,
        hint('新成员与原负责人共享输入，直接交回原负责人。每次分工要先确认保存，进行中的任务不变。'));
      foot.append(btn('取消',close,'subtle'),btn('交给 Sub-PM',()=>{
        if (JSON.stringify(team())!==JSON.stringify(t)) return warn('团队已变更，请重新选择。');
        close();
        s.staff={team:t.id,scope:{kind:'package',flow:f.id,step:pick.value},base:JSON.stringify(t)};
        go('staff');
        $('#member-input')?.focus();
      },'primary','arrow'));
    },'light','team');
  }

  function skills() {
    const {content,foot}=modal('PM 管理技能');
    content.append(hint('主 PM 按目标决定分工，Sub-PM 只规划指定的工作包。'));
    for (const item of s.data.pmp) {
      content.append(box('brief-step',node('strong',item.title),node('small',item.id),node('p',item.description)));
    }
    foot.append(btn('完成',close,'primary'));
  }

  function report(r,x) {
    if (!s.data.teams.some(t=>t.id===r.team)) return;
    s.staff={team:r.team,scope:{kind:'checkpoint',run:r.id,step:x.id}};
    go('staff');
  }

  function reportPage(scope) {
    const r=s.data.runs.find(x=>x.id===scope.run && x.team===s.staff.team);
    const i=r?.flow.steps.findIndex(x=>x.id===scope.step);
    if (!r || i<0) return box('work-page',heading('任务已删除','关联的简报也已清除。',
      btn('任务总览',()=>go('tasks'),'light','back')));
    const x=r.flow.steps[i];
    const el=a.teams.chat({id:'pm',name:'Sub-PM'},'Sub-PM 简报 · '+x.name,
      '可追问当前步骤的阻塞和下一个决定。只提供下方交接信息与本次问题，简报不能修改任务或批准交付。');
    const lines=[r.handoffs[i]];
    if (r.paused) lines.push('已暂停安排，正在执行的步骤可能继续。');
    const accepted=[];
    if (r.cancelled) {
      lines.push('团队不再安排后续步骤。');
      const prefix='你已停止团队后续工作。已接单的项目须在现场停止 · ';
      const event=r.events.findLast(e=>e.note.startsWith(prefix));
      if (event) {
        const ids=event.note.slice(prefix.length).split('、');
        lines.push('停止时已有 '+ids.length+' 张单被接走，请到项目现场核对。');
        r.stages.forEach((stage,j)=>{
          if (stage.ticket && ids.includes(stage.ticket)) accepted.push({id:stage.ticket,project:r.flow.steps[j].project});
        });
      }
    }
    if (x.review) lines.push('本项需用户确认。');
    r.flow.steps.forEach((step,j)=>{
      if (x.after.includes(step.id)) lines.push('输入  '+r.handoffs[j]);
      if (step.after.includes(x.id)) lines.push('下游  '+r.handoffs[j]);
    });
    const facts=box('brief-step pmp-facts',node('strong','当前交接'),node('p',lines.join('\n'),'prose'));
    const labels={queued:'排队',running:'执行中',needs_review:'待复核',accepted:'已验收',accepted_manual:'人工验收',reworked:'已退回',cancelled:'已取消',failed:'失败'};
    for (const item of accepted) {
      const row=current()?.portfolio?.tickets?.find(t=>t.id===item.id && t.project===item.project && t.assignment?.run===r.id);
      const status=row && labels[row.state] && row.updatedAtMs ?
        '账本最后记录：'+labels[row.state]+' · '+new Date(row.updatedAtMs).toLocaleString('zh-CN')+'；尚未确认停止，请到项目核对现场状态。' : '尚未确认停止，请到项目现场核对。';
      facts.append(node('p','项目 '+item.project+' · 工单 '+item.id+' · '+status,'prose'),
        btn('打开项目工单',()=>ticket(item.id),'light','projects'));
    }
    el.querySelector('.messages').append(facts);
    return box('designer pmp-thread',el);
  }

  function page() {
    const {scope,team:group}=s.staff;
    if (scope.kind==='checkpoint') return reportPage(scope);
    const pack=scope.kind==='package';
    const f=team()?.flows.find(x=>x.id===scope.flow);
    const step=f?.steps.find(x=>x.id===scope.step);
    if (pack && (!step || group!==s.team)) return a.flows.page();
    const title=pack?'Sub-PM 分工 · '+step.name:'PMP 组队';
    const description=pack?'说明还缺哪些独立交付。原负责人继续汇总，按原来的条件验收。':
      '告诉主 PM 要交付什么、范围有多大、怎样算完成。简单的事一人做，多人并行时从中选一人汇总。';
    const el=a.teams.chat({id:'pm',name:pack?'Sub-PM':'主 PM'},title,description);
    const bar=el.firstChild;
    bar.append(btn('管理技能',skills,'subtle','book'));
    if (!pack) bar.append(btn('手动分工',manual,'light','plus'));
    const intro=el.querySelector('.thread-intro');
    if (intro && step) intro.append(node('p',step.instruction,'prose'));
    if (intro) intro.append(hint('先审阅建议，保存分工后再单独运行。'));
    return box('designer pmp-thread',el);
  }

  function manual() {
    const {content,foot}=modal('手动分工',true);
    const name=input('','例如，发布小组'), goal=input('','范围、需要的结果和完成条件',2);
    const entries=box('pmp-entries'), rows=[];
    const summary=hint('');
    const add=btn('添加交付',()=>appendRow(true),'light','plus');
    function update() {
      add.disabled=rows.length>=6;
      summary.textContent=rows.length===1?'一人直接交付给你验收。':'各项可并行，选一位成员汇总后交给你验收。';
      for (const [index,row] of rows.entries()) {
        row.remove.disabled=rows.length===1;
        row.radio.disabled=rows.length===1;
        row.heading.textContent='交付 '+(index+1);
      }
      if (!rows.some(row=>row.radio.checked)) rows[0].radio.checked=true;
    }
    function appendRow(focus=false) {
      if (rows.length>=6) return;
      const owner=input('','例如，编辑'),output=input('','例如，更新说明'),check=input('','例如，逐项列出对用户的影响');
      const radio=node('input');
      radio.type='radio';radio.name='pmp-lead';
      const lead=node('label',undefined,'tick');
      lead.append(radio,node('span','负责汇总'));
      const heading=node('strong');
      const remove=glyph('close','移除此项',()=>{
        if (rows.length===1) return;
        rows.splice(rows.indexOf(row),1);
        entry.remove();
        update();
      });
      const row={owner,output,check,radio,heading,remove};
      const entry=box('pmp-entry',box('line',heading,box('work-actions',lead,remove)),
        box('pmp-fields',label('负责人',owner),label('交付物',output),label('验收标准',check)));
      rows.push(row);
      entries.append(entry);
      update();
      if (focus) owner.focus();
    }
    content.append(hint('无需模型。每项由不同的人负责，最多六项。保存后可在 Agent Flow 中编辑或运行。'),
      label('团队名称',name),label('交付目标',goal),entries,box('line',add,summary));
    appendRow();
    foot.append(btn('取消',close,'subtle'),btn('保存分工',()=>{
      const packages=rows.map(row=>({owner:row.owner.value.trim(),output:row.output.value.trim(),check:row.check.value.trim()}));
      const plan={name:name.value.trim(),goal:goal.value.trim(),lead:rows.find(row=>row.radio.checked).owner.value.trim(),packages};
      if (!plan.name || !plan.goal || packages.some(p=>!p.owner || !p.output || !p.check)) {
        return warn('请填写团队名称、目标和每项分工的三个字段。');
      }
      return act({action:'create_flat',plan},saved);
    },'primary','check'));
    name.focus();
  }

  function saved(id) {
    s.team=id;
    s.role=s.scope=s.owner=s.fileSearch='';
    go('flows');
    a.flash('已保存分工，可选择流程运行。');
  }

  function refine(turn,text='') {
    if (!a.current()?.model) return warn('请先选择模型。');
    const {content,foot}=modal('补充分工条件');
    const extra=input(text,'例如，保留原来两项工作，改由质量工程师汇总。',4);
    content.append(node('strong','这轮要求'),node('p',turn.input,'prose'),
      label('补充条件',extra,'带入所选分工关联的要求、最近答复和建议。最多关联四轮。'),
      hint('将生成一份完整的新建议，保存前不会变更团队。'));
    foot.append(btn('取消',close,'subtle'),btn('提交补充',()=>{
      if (!extra.value.trim()) return warn('请填写要补充或调整的内容。');
      return act({action:'refine_staff',turn:turn.id,input:extra.value.trim()});
    },'primary','send'));
    extra.focus();
  }

  function card(turn) {
    if (!turn.staffingPreview || turn.staffingStale) return hint('配置已变更，请重新规划。');
    const plan=turn.proposal;
    const flow=plan.flows.find(f=>f.id===(turn.planning.flow||'main'));
    const lines=turn.staffingPreview;
    const result=box('plan-card',node('strong',lines[0]),hint(lines.at(-1)));
    result.append(a.flows.graph(plan,flow,null,true),btn('核对分工',()=>{
      const {content,foot}=modal('核对分工',true);
      content.append(node('h3',lines[0]));
      for (const line of lines.slice(1,-1)) {
        const first=line.indexOf('\n');
        content.append(box('brief-step',node('strong',line.slice(0,first)),node('p',line.slice(first+1),'prose')));
      }
      content.append(node('p',lines.at(-1)),a.flows.graph(plan,flow),
        hint('只保存分工，暂不运行。文字交付不能申请项目工具或自动触发。'));
      foot.append(btn('返回',close,'subtle'),btn('保存分工',()=>act({action:'apply_proposal',turn:turn.id},saved),'primary','check'));
    },'primary','arrow'));
    return result;
  }

  function owners() {
    const rows=s.data.responsibilities || [];
    const filter=select([['','全部团队'],...s.data.teams.map(t=>[t.id,t.name])],s.ownersTeam,'按团队查看分工');
    filter.onchange=()=>{s.ownersTeam=filter.value;render();};
    const visible=rows.filter(d=>!filter.value || d.team===filter.value);
    const root=box('work-page',heading('分工与阻塞','按当前任务记录排序，先处理待验收和失败项。',btn('任务总览',()=>go('tasks'),'light','back')),
      box('line',filter,hint(visible.length+' 项待交付 · 影响项只计直接等待的下一步')));
    if (!visible.length) {
      root.append(box('empty-work',node('h3','没有未完成的团队分工'),btn('查看工作流程',()=>go('flows'),'light','flows')));
      return root;
    }
    const list=box('pmp-duties');
    for (const duty of visible) {
      const run=s.data.runs.find(r=>r.id===duty.run);
      if (!run) continue;
      const owner=box('pmp-name',a.avatar({id:duty.role,name:duty.owner}),
        box('',node('strong',duty.owner),hint(duty.teamName)));
      const output=box('',node('strong',duty.output),hint(run.goal));
      const pending=duty.waitingOn.length?'等 '+duty.waitingOn.join('、'):'';
      const detail=[pending,duty.downstream?'影响 '+duty.downstream+' 项':'',duty.parallel>1?'同时在手 '+duty.parallel+' 项':''].filter(Boolean).join(' · ');
      const progress=box('',node('strong',(duty.paused?'已暂停 · ':'')+duty.next),hint(detail));
      const open=btn('查看步骤',()=>{
        go('run',duty.run);
        const target=document.getElementById('step-'+duty.step);
        target?.scrollIntoView({block:'center'});
        target?.classList.add('focus-step');
        setTimeout(()=>target?.classList.remove('focus-step'),1400);
      },'light','arrow');
      list.append(box('pmp-duty '+duty.phase,owner,output,progress,open));
    }
    root.append(list);
    return root;
  }

  return {create,skills,thread,command,page,packageButton,card,owners,report,refine};
}
