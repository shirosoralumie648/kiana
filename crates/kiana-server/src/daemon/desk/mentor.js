// Owner controls. The invitation secret is displayed once and is never in
// a board snapshot, downloaded team definition, request path or local storage.
'use strict';
function workMentor(a) {
  const {s,node,box,btn,heading,label,input,select,toggle,modal,close,confirm,go,flash,warn,manage,current}=a;
  const note=text=>node('p',text,'note');
  const activeFor=t=>(s.data.grants||[]).filter(g=>g.team===t.id);
  function link(data) {
    const {content,foot}=modal('本机协作链接');
    const field=input(location.origin+'/join#'+data.secret,'',3);
    field.readOnly=true;field.className='grant-link';
    content.append(label('协作链接',field),
      note('链接只显示一次。仅供能访问此电脑本机工作台的受邀人使用。不要公开发布，持有链接的人就能使用此次授权。'),
      note('有效期 2 小时。关闭工作台、撤销邀请或修改团队配置后失效。'));
    foot.append(btn('关闭',close,'subtle'),btn('复制链接',async ev=>{
      field.select();
      try {
        await navigator.clipboard.writeText(field.value);
        ev.currentTarget?.setAttribute('aria-label','已复制链接');
        if (field.isConnected) content.append(note('已复制。'));
      } catch {
        if (field.isConnected) content.append(note('已选中链接，请按系统复制快捷键。'));
      }
    },'primary'));
    field.select();
  }
  function invite(team,person) {
    const flows=team.flows.filter(f=>f.trigger.kind==='manual' && f.steps.every(x=>!x.project));
    const {content,foot}=modal('协作邀请');
    const kind=select([['mentor','带教一名成员'],['flow','发起一个文字流程']],'mentor','协作权限');
    const who=input(person?.mentor||'','用来标记建议或任务来源');
    const target=select(team.roles.map(p=>[p.id,p.name]),person?.id,'带教对象');
    const flow=select(flows.map(f=>[f.id,f.name]),null,'开放的流程');
    const uses=select([[1,'1 次'],[2,'2 次'],[3,'3 次']],1,'可发起次数');
    const include=toggle('同时分享这名成员的现有文字资料');
    const mentor=box('grant-note',label('成员',target),include.item,
      note('对方可以阅读职责与交付标准，提交一次修改建议和一份新增资料。采用建议后，会把受邀人登记为带教人。'));
    const detailed=box('');
    const start=box('grant-note',label('手动文字流程',flow),label('允许发起',uses),detailed,
      note('对方只能查看自己任务的进度。完成后，由你决定是否分享具体交付。'));
    const send=btn('生成本机邀请',()=>{
      const teach=kind.value==='mentor';
      if (!who.value.trim()) return warn('请填写受邀人称呼。');
      if (JSON.stringify(team)!==JSON.stringify(a.team())) return warn('团队已发生变化，请重新核对。');
      if (!teach && !current()?.model) return warn('请先选择文字流程要使用的模型。');
      return manage({action:'create',team:team.id,label:who.value.trim(),kind:kind.value,
        target:teach?target.value:flow.value,uses:teach?1:Number(uses.value),includeKnowledge:teach&&include.el.checked},link);
    },'primary','team');
    const refresh=()=>{
      const teach=kind.value==='mentor', f=flows.find(item=>item.id===flow.value);
      start.hidden=teach;mentor.hidden=!teach;
      send.disabled=teach?!target.value:!f;
      detailed.replaceChildren(f?
        note('每次发起会使用你的模型和成员资料，执行 '+f.steps.length+' 个步骤。评审退回会增加模型调用。'):
        note('需要一个手动触发、无项目步骤的文字流程。'));
    };
    kind.onchange=flow.onchange=refresh;refresh();
    content.append(label('受邀人称呼',who),label('授权范围',kind),mentor,start,
      note('链接仅限本机协作，2 小时内有效。不会分享私人对话、其他成员或项目目录。'));
    foot.append(btn('返回',close,'subtle'),send);
    who.focus();
  }
  function decide(t,g) {
    const old=t.roles.find(p=>p.id===g.target);
    const {lesson,id}=g.suggestion;
    const {content,foot}=modal('核对带教人建议',true);
    content.append(node('h3',old.name),note('来自 '+g.label+'。采用后会将对方登记为带教人，保留既有资料和工具。'));
    for (const [key,title] of [['duty','职责'],['standard','交付标准']]) {
      content.append(node('h3',title),box('two',box('resource',note('当前'),node('p',old[key],'prose')),
        box('resource',note('建议'),node('p',lesson[key],'prose'))));
    }
    if (lesson.resource) content.append(node('h3','新增资料 · '+lesson.resource.name),node('p',lesson.resource.text,'prose'));
    content.append(note('请检查上述文字。采用后会改变该成员的模型输入，所有当前团队邀请随之失效。'));
    const choose=accept=>manage({action:'decide',id:g.id,submission:id,accept},()=>flash(accept?'已更新成员能力':'已拒绝带教建议'));
    foot.append(btn('拒绝建议',()=>choose(false),'danger left'),btn('稍后处理',close,'subtle'),btn('采用建议',()=>choose(true),'primary','check'));
  }
  function release(g,run,record) {
    const {content,foot}=modal('分享一份交付',true);
    const options=run.flow.steps.map(x=>[x.id,x.name]);
    const choice=select(options,record.released||options.at(-1)[0],'分享的步骤');
    const preview=node('p','','prose');
    const update=()=>{
      const d=run.stages.find(p=>p.id===choice.value).deliveries.at(-1);
      preview.textContent=d.edited??d.text;
    };
    choice.onchange=update;update();
    content.append(node('h3',g.label+' · '+run.flow.name),label('交付内容',choice),preview,
      note('只分享上方文字。请先确认没有私人资料或不应公开的内容。再次分享会替换之前的版本。'));
    const commit=step=>manage({action:'release',id:g.id,run:run.id,step},()=>flash(step?'已向本次邀请分享交付':'已收回后续查看权限'));
    if (record.released) foot.append(btn('收回分享',()=>commit(''),'danger left'));
    foot.append(btn('取消',close,'subtle'),btn('确认分享',()=>commit(choice.value),'primary','check'));
  }
  function panel(t) {
    const active=activeFor(t);
    const area=box('grant-list',box('section-title',node('h3','本次协作'),
      btn('新邀请',()=>invite(t),'subtle','plus')));
    if (!active.length) area.append(note('邀请他人在本机带教成员，或开放单个文字流程。已有任务和个人对话保持私有。'));
    for (const g of active) {
      const revoke=()=>confirm('撤销这次邀请？','邀请会立即失效，未处理的建议将丢弃。已经发起的任务会保留。','撤销邀请',
        ()=>manage({action:'revoke',id:g.id},()=>flash('已撤销邀请')),true);
      const card=box('grant-card',box('line',node('strong',g.label+' · '+g.title),btn('撤销邀请',revoke,'subtle')));
      area.append(card);
      if (g.kind==='mentor') {
        card.append(box('line',note((g.includeKnowledge?'已分享成员资料':'仅职责和标准')+
          (g.suggestion?' · 建议待核对':' · 等待带教建议')),g.suggestion&&btn('核对带教人建议',()=>decide(t,g),'light','edit')));
      } else {
        card.append(note('仅此文字流程 · 剩余 '+g.remaining+' 次'));
        for (const record of g.runs) {
          const run=s.data.runs.find(r=>r.id===record.id);
          if (!run) {card.append(note('任务已删除'));continue;}
          card.append(box('line grant-result',btn(run.goal,()=>go('run',run.id),'subtle','tasks'),
            run.status==='completed'?btn(record.released?'管理分享':'分享交付',()=>release(g,run,record),'light','send'):null));
        }
      }
    }
    return area;
  }
  return {panel,invite};
}
