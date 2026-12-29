'use strict';
function workTeams(a) {
  const {s,$,node,box,btn,glyph,icon,avatar,label,input,select,toggle,uid,clone,date,heading,
    team,role,close,modal,confirm,warn,flash,act,saveTeam,go,render,current,settings} = a;
  const pm = {id:'pm',name:'团队助理',duty:'协调这个团队，跟进进展，推荐适合本次目标的流程。'};
  const tools = [['read','读取'],['ls','目录'],['find','查找'],['grep','检索'],['edit','编辑'],['write','写入'],['bash','命令行']];
  const hint = text => node('p',text,'note');
  const pending = t => ['working','queued'].includes(t.state);
  const roster = () => [pm,...team()?.roles||[]];
  const rosterItem = p => [avatar(p),box('name-stack',node('strong',p.name),node('small',p.duty))];

  function memberLink(p) {
    const latest = s.data.turns.findLast(t=>t.team===s.team && t.role===p.id && !t.configure);
    const working = s.data.runs.find(r=>r.team===s.team && r.flow.steps.some((x,i)=>
      x.role===p.id && ['working','project'].includes(r.stages[i].phase)));
    const b = btn('',()=>go('member',p.id),'person');
    const note = working?.goal || (latest && (pending(latest) ? '正在回复…' : latest.answer)) || p.duty;
    b.append(avatar(p),box('name-stack',node('strong',p.name),node('small',note)));
    if (working || latest && pending(latest)) b.append(node('span','','pulse'));
    b.setAttribute('aria-label','与'+p.name+'对话');
    b.setAttribute('aria-current',String(s.screen==='member' && s.role===p.id));
    return b;
  }
  function choose(t,screen='teams') {
    s.team=t.id;s.role='';s.scope='';s.filter='';s.owner='';s.search='';
    go(screen);
  }
  function page() {
    const t=team();
    const header=heading('我的团队','按工作主题切换，成员和流程分别保存。',
      btn('PMP 组队',()=>a.pmp.create(),'light','flows'),btn('导入模板',a.starters.importTeam,'subtle','book'),
      btn('项目交付',a.starters.delivery,'light','projects'),btn('创建团队',create,'primary','plus'));
    const cards=box('team-tiles');
    for (const item of s.data.teams) {
      const b=btn('',()=>choose(item),'team-tile');
      if (s.data.grants?.some(g=>g.team===item.id && g.suggestion)) b.append(node('small','有带教建议','review'));
      const portraits=box('faces');
      for (const p of item.roles.slice(0,5)) portraits.append(avatar(p));
      b.append(box('line',node('strong',item.name),item.id===t?.id ? icon('check') : null),
        hint(item.brief),box('line',portraits,node('small',item.roles.length+' 位成员 · '+item.flows.length+' 个流程')));
      b.setAttribute('aria-pressed',String(item.id===t?.id));
      cards.append(b);
    }
    const content=box('work-page',header,cards);
    if (!t) {
      content.append(templatesPanel(),btn('用一句话组队',()=>design(true),'primary','star'));
      return content;
    }
    content.append(box('section-title',node('h3',t.name),box('work-actions',
      btn('导出模板',()=>a.starters.exportTeam(t),'subtle','download'),btn('编辑团队',()=>editTeam(t),'subtle','edit'),btn('请助理完善',()=>design(false),'light','star'))),
      node('p',t.brief,'prose'),hint(t.projects.length ? '已关联项目  '+t.projects.join(' · ') : '团队未关联项目，成员只能交付文字。'));
    const links=box('quick-links');
    for (const [name,id] of [['工作流程','flows'],['任务总览','tasks'],['产物空间','files']]) {
      links.append(btn(name,()=>go(id),'light',id));
    }
    links.append(btn('协作邀请',()=>a.mentor.invite(t),'light','team'));
    content.append(links,box('section-title',node('h3','团队成员'),btn('创建成员',()=>editMember(),'subtle','plus')));
    const list=box('member-grid');
    for (const p of roster()) {
      const b=btn('',()=>go('member',p.id),'member-card');
      b.append(...rosterItem(p),icon('arrow'));
      list.append(b);
    }
    content.append(list,a.mentor.panel(t));
    return content;
  }
  function templatesPanel() {
    const templates=box('template-grid');
    for (const template of s.data.templates) {
      const b=btn('',()=>editTeam(null,template),'template');
      const faces=box('faces');
      for (const p of template.roles) faces.append(avatar(p));
      b.append(faces,node('strong',template.name),hint(template.brief),node('small',template.flows[0].name+'  ·  '+template.flows[0].steps.length+' 步'));
      templates.append(b);
    }
    return box('templates',node('h3','从已有分工开始'),templates);
  }
  function create() {
    const {content,foot}=modal('创建团队',true);
    const request=input('','例如，组建产品发布小组。产品经理整理需求，研发和设计并行评估，最后等我确认。',3);
    content.append(label('告诉管家你想做什么',request),
      box('line',hint('确认方案后才创建团队。'),btn('生成组队方案',()=>{
        if (!request.value.trim()) return warn('先描述要完成的事，或直接选一个模板。');
        if (!current().model) return warn('请先选择模型。也可以直接用下面的模板。');
        design(true,request.value);
      },'primary','star')),templatesPanel());
    foot.append(btn('PMP 组队',()=>a.pmp.create(request.value.trim()),'light','flows'),btn('导入模板',a.starters.importTeam,'subtle left','book'),
      btn('从空白团队开始',()=>editTeam(),'subtle','plus'),btn('项目交付',a.starters.delivery,'light','projects'));
    request.focus();
  }
  function editTeam(original,template) {
    const base=clone(original || template || {name:'',brief:'',projects:[],roles:[],flows:[]});
    if (!original) base.id=uid('t');
    if (template) {
      for (let i=2;s.data.teams.some(x=>x.name===base.name);i++) base.name=template.name+' '+i;
    }
    const {content,foot}=modal(original?'编辑团队':template?'使用团队模板':'创建空白团队');
    const name=input(base.name,'例如，研发组'), brief=input(base.brief,'共同目标、分工背景与工作边界',3);
    content.append(label('团队名称',name),label('团队背景',brief,'本团队的文字任务和成员对话使用这段背景。'));
    if (template) {
      content.append(node('h3','成员与分工'));
      for (const p of base.roles) content.append(box('preview-row',avatar(p),box('',
        node('strong',p.name),node('p',p.duty,'prose'),hint('交付标准 · '+p.standard))));
      for (const f of base.flows) {
        content.append(node('h3',f.name),hint(f.goal),a.flows.graph(base,f));
        if (template.imported) for (const x of f.steps) {
          content.append(box('brief-step',node('strong',x.name),node('p',x.instruction,'prose')));
        }
      }
      if (!base.flows.length) content.append(hint('模板只包含成员，创建后可添加流程。'));
      delete base.imported;
    }
    const choices=box('tool-list'), projects=[];
    const names=new Set([...(current()?.portfolio.projects||[]),...base.projects]);
    for (const p of names) {
      const {item,el}=toggle(p,base.projects.includes(p));
      choices.append(item);projects.push([p,el]);
    }
    content.append(node('h3','关联本机项目'),choices,hint(names.size?
      '关联项目后，还需给执行成员选择项目工具。工单仍由项目端接单。':'在项目目录运行 kiana work link 项目别名，刷新后即可关联。'));
    if (original) foot.append(btn('删除团队',()=>confirm('删除'+original.name+'？',
      '将删除成员配置、资料与对话。已结束任务的版本历史保留。','删除团队',
      ()=>act({action:'delete_team',team:original.id},()=>go('teams')),true),'danger left'));
    foot.append(btn('取消',close,'subtle'),btn(original?'保存团队':'确认创建',()=>{
      const next={...base,name:name.value.trim(),brief:brief.value.trim(),projects:projects.filter(([,el])=>el.checked).map(([p])=>p)};
      return saveTeam(next,original,()=>choose(next,template?'flows':'teams'));
    },'primary'));
    name.focus();
  }

  function editMember(p) {
    const t=team();
    if (!t) return create();
    const {content,foot}=modal(p?'成员能力配置':'创建成员',true);
    const name=input(p?.name,'例如，产品经理'), mentor=input(p?.mentor,'负责人或带教人，可留空');
    const duty=input(p?.duty,'负责哪些工作，什么时候应该上报？',3);
    const standard=input(p?.standard,'写清交付格式、质量要求和需要核实的内容。',3);
    const pairs=tools.map(([id,text])=>[id,toggle(text+' · '+id,p?.tools.includes(id))]);
    content.append(box('two',label('成员名称',name),label('带教人',mentor)),label('职责',duty),label('交付标准',standard),
      node('h3','项目工具'),box('tool-list',...pairs.map(([,x])=>x.item)),
      hint('这是项目执行时的工具上限。命令行可执行程序并修改文件。日常对话与文字任务均无工具。'));
    const resources=box('resources');
    const addResource=(resource={})=>{
      const title=input(resource.name,'资料名称');
      const body=input(resource.text,'粘贴规范、示例或参考资料',4);
      const file=node('input');file.type='file';file.accept='.md,.txt,.csv,.json,text/*';file.hidden=true;
      const row=box('resource',box('line',title,btn('导入文本',()=>file.click(),'subtle','book'),
        glyph('close','移除资料',()=>row.remove())),body,file);
      file.onchange=async()=>{
        const selected=file.files[0];
        if (!selected) return;
        if (selected.size>12288) return warn('单份文字资料不能超过 12 KiB。');
        const text=await selected.text();
        if (!row.isConnected) return;
        if (!title.value) title.value=selected.name;
        body.value=text.replaceAll('\r\n','\n');
      };
      resources.append(row);
    };
    for (const entry of p?.knowledge||[]) addResource(entry);
    content.append(box('section-title',node('h3','成员资料'),btn('添加资料',()=>addResource(),'subtle','plus')),
      hint('单份 12 KiB，合计 24 KiB。只随该成员的文字工作和单聊发送给当前模型。'),resources);
    if (p) foot.append(btn('移除成员',()=>confirm('移除'+p.name+'？','清除这位成员的单聊和配置。历史任务保留原分工。','确认移除',
      ()=>saveTeam({...t,roles:t.roles.filter(x=>x.id!==p.id)},t,()=>go('teams')),true),'danger left'));
    foot.append(btn('取消',close,'subtle'),btn('保存成员',()=>{
      const knowledge=[...resources.children].map(r=>({name:r.querySelector('input').value.trim(),text:r.querySelector('textarea').value.trim()}));
      const next={id:p?.id||uid('p'),name:name.value.trim(),mentor:mentor.value.trim(),duty:duty.value.trim(),
        standard:standard.value.trim(),tools:pairs.filter(([,v])=>v.el.checked).map(([id])=>id),knowledge};
      const roles=p?t.roles.map(r=>r.id===p.id?next:r):[...t.roles,next];
      return saveTeam({...t,roles},t,()=>go('member',next.id));
    },'primary'));
    name.focus();
  }

  function assign(id,initial='') {
    const t=team();
    if (!t) return create();
    if (!t.roles.length) return editMember();
    const {content,foot}=modal('单次委派');
    const person=select(t.roles.map(p=>[p.id,p.name]),id,'负责人');
    const goal=input(initial,'描述本次任务的目标与需要交付的内容',4);
    const review=toggle('交付后需要我确认',true);
    const project=select([['','文字产物'],...t.projects.map(x=>[x,'项目 · '+x])],'','执行位置');
    const checks=input('','file:README.md exists',3);
    const panel=box('project-criteria',label('验收条件',checks,'每行一条，使用 file:、file_written: 或 tests_passed:。'),
      hint('工单发给该项目，现场确认后才执行。交付以独立验收为准。'));
    const meta=hint('');
    const update=()=>{
      panel.hidden=!project.value;
      const p=t.roles.find(p=>p.id===person.value);
      meta.textContent=project.value ? (p.tools.length ? '工具上限 · '+p.tools.join('、') : '这位成员还没有项目工具。请先在能力配置中选择。')
        : '文字任务由当前模型处理，不会访问项目目录。';
    };
    person.onchange=project.onchange=update;update();
    content.append(box('two',label('交给谁',person),label('交付方式',project)),meta,label('本次目标',goal),panel,review.item);
    foot.append(btn('取消',close,'subtle'),btn('确认委派',()=>{
      if (!current().model && !project.value) return warn('请先选择模型。');
      if (team()!==t && JSON.stringify(team())!==JSON.stringify(t)) return warn('团队状态有变化，请核对配置。');
      return act({action:'assign',team:t.id,role:person.value,goal:goal.value.trim(),review:review.el.checked,
        project:project.value,checks:project.value?a.flows.checks(checks.value):[]},key=>go('run',key));
    },'primary','send'));
    goal.focus();
  }

  function mention() {
    const {content}=modal('选择收件人');
    const home=$('#composer textarea');
    const list=box('recipient-choices');
    const options=select(s.data.teams.map(t=>[t.id,t.name]),s.team,'选择团队');
    if (s.data.teams.length>1) content.append(label('选择团队',options));
    content.append(list);
    function refreshChoices() {
      list.replaceChildren();
      const chosen=s.data.teams.find(t=>t.id===options.value);
      if (!chosen) return;
      for (const p of [pm,...chosen.roles]) {
        const b=btn('',()=>{
          close();
          const prefix=s.data.teams.length>1 ? chosen.name+'/' : '';
          const names=s.data.teams.flatMap(t=>[pm,...t.roles].flatMap(x=>['@'+x.name+' ','@'+t.name+'/'+x.name+' ']));
          const old=names.sort((a,b)=>b.length-a.length).find(s=>home.value.startsWith(s));
          home.value='@'+prefix+p.name+' '+home.value.slice(old?.length||0);
          home.focus();home.dispatchEvent(new Event('input'));
        },'member-card');
        b.append(...rosterItem(p));list.append(b);
      }
    }
    options.onchange=refreshChoices;
    refreshChoices();
  }
  function thread() {
    if (s.screen==='staff') return a.pmp.thread();
    const design=s.screen==='designer', configure=design||s.screen==='teacher';
    const group=design && s.newTeam ? '' : s.team;
    const roleId=design?'pm':s.role;
    const key=JSON.stringify([group,roleId,configure]);
    const turns=s.data.turns.filter(t=>!t.planning && t.team===group && t.role===roleId && t.configure===configure);
    return {group,roleId,configure,key,turns};
  }
  function design(fresh,text='') {
    close();
    s.newTeam=fresh;
    go('designer');
    if (text) send(text);
    else $('#member-input')?.focus();
  }
  async function send(text) {
    const {group,roleId,configure,key,turns}=thread();
    s.drafts.set(key,text);
    const input=$('#member-input');
    if (input) input.value=text;
    if (!current()?.model) return warn('请先选择模型。草稿已保留。');
    if (turns.some(pending)) return warn('这位成员正在回复。草稿已保留。');
    if (!text.trim()) return;
    const command=s.screen==='staff'?a.pmp.command(text.trim()):{action:'talk',team:group,role:roleId,input:text.trim(),configure};
    if (!command) return;
    if (await act(command)) {
      if (s.drafts.get(key)===text) s.drafts.delete(key);
      render();
    }
  }
  function lesson(turn) {
    const next=turn.proposal.roles.find(p=>p.id===turn.role), old=role(turn.role);
    const {content,foot}=modal('核对带教建议',true);
    content.append(node('h3',old.name),hint('只更新这位成员。既有资料、工具、项目和在途任务保持原样。'));
    for (const [key,name] of [['duty','职责'],['standard','交付标准']]) {
      content.append(node('h3',name),box('two',box('resource',hint('当前'),node('p',old[key],'prose')),
        box('resource',hint('建议'),node('p',next[key],'prose'))));
    }
    for (const doc of next.knowledge.slice(old.knowledge.length))
      content.append(node('h3','新增资料 · '+doc.name),node('p',doc.text,'prose'));
    foot.append(btn('返回',close,'subtle'),btn('采用带教建议',()=>act({action:'apply_proposal',turn:turn.id},()=>{
      go('member',turn.role);flash('成员能力已更新');
    }),'primary','check'));
  }
  function reviewPlan(turn) {
    const t=turn.proposal;
    const {content,foot}=modal('核对团队方案',true);
    content.append(node('h3',t.name),node('p',t.brief,'prose'));
    for (const p of t.roles) {
      content.append(box('preview-row',avatar(p),box('',node('strong',p.name),node('p',p.duty),hint('交付标准 · '+p.standard),
        p.tools.length && hint('保留项目工具 · '+p.tools.join('、')) || null)));
    }
    for (const f of t.flows) {
      content.append(node('h3',f.name),hint(f.goal+' · '+a.flows.when(f)),a.flows.graph(t,f));
      for (const [i,x] of f.steps.entries()) content.append(box('brief-step',node('strong',i+1+'. '+x.name),hint(x.instruction)));
    }
    content.append(hint(turn.team?'采用后更新当前团队的角色和流程，进行中的任务仍保留原配置。':'确认后才会创建这个团队。'));
    foot.append(btn('返回',close,'subtle'),btn('采用方案',()=>act({action:'apply_proposal',turn:turn.id},id=>{
      s.team=id;go('flows');
    }),'primary','check'));
    if (t.flows.length===1 && t.flows[0].steps.every(x=>!x.project)) {
      foot.append(btn('采用并运行',()=>act({action:'apply_proposal',turn:turn.id,flow:t.flows[0].id},id=>{
        s.team=t.id;go('run',id);
      }),'light','play'));
    }
  }
  function card(t) {
    const plan=t.proposal, suggestion=t.suggestion;
    if (plan && t.planning) return a.pmp.card(t);
    if (plan && t.role!=='pm') {
      const member=plan.roles.find(p=>p.id===t.role);
      return box('plan-card',box('line',node('strong',member.name+' · 带教建议'),avatar(member)),
        node('p',member.standard,'prose'),btn('核对带教建议',()=>lesson(t),'primary','arrow'));
    }
    if (plan) {
      const faces=box('faces',...plan.roles.map(p=>avatar(p)));
      const summary=plan.roles.map(p=>p.name).join('、');
      const result=box('plan-card',box('line',node('strong',plan.name),faces),hint(summary));
      if (plan.flows[0]) result.append(a.flows.graph(plan,plan.flows[0],null,true));
      result.append(btn('核对方案',()=>reviewPlan(t),'primary','arrow'));
      return result;
    }
    if (suggestion) {
      const member=role(suggestion.role);
      if (member) return box('plan-card',box('line',node('strong','交给'+member.name),avatar(member)),
        node('p',suggestion.goal,'prose'),btn('核对并委派',()=>assign(member.id,suggestion.goal),'primary','send'));
      const flow=team()?.flows.find(f=>f.id===suggestion.flow);
      if (flow) return box('plan-card',node('strong',flow.name),node('p',suggestion.goal,'prose'),
        btn('核对并运行',()=>a.flows.start(flow,suggestion.goal),'primary','play'));
    }
    return null;
  }
  function chat(person,title,description) {
    const {turns,key,configure}=thread();
    const messages=box('messages');
    messages.setAttribute('role','log');
    if (!turns.length) {
      messages.append(box('thread-intro',avatar(person,'large'),node('h2',title),node('p',description)));
    }
    for (const t of turns) {
      const live=pending(t);
      const msg=box('thread-pair',box('from-user',node('div',t.input,'prose')),
        box('thread-heading',avatar(person),node('strong',title),node('small',date(t.created))));
      if (t.refines) msg.append(hint('补充条件 · 沿用所选分工'));
      const answer=t.state==='cancelled'?'已停止':live?'正在处理…':t.answer;
      msg.append(node('div',answer,'prose response '+t.state));
      if (t.reportOutdated) msg.append(hint('这份简报生成后进展有变化，请看最新记录。'));
      const proposal=card(t);
      if (proposal) msg.append(proposal);
      const actions=box('work-actions');
      if (live) actions.append(btn('停止回复',()=>act({action:'cancel_turn',turn:t.id}),'subtle'));
      else {
        if (t.state==='failed'||t.state==='cancelled') {
          const prior=t.refines && turns.find(p=>p.id===t.refines);
          if (prior) actions.append(btn('重新补充',()=>a.pmp.refine(prior,t.input),'subtle'));
          else if (!t.refines) actions.append(btn('重新发送',()=>send(t.input),'subtle'));
        } else if (t.planning && t.planning.kind!=='checkpoint' && !t.staffingStale) {
          actions.append(btn('补充条件',()=>a.pmp.refine(t),'light','edit'));
        }
        actions.append(btn('删除这轮',()=>confirm('删除这轮对话？','删除后将不再作为对话上下文使用。','删除',
          ()=>act({action:'delete_turn',turn:t.id}),true),'subtle'));
      }
      msg.append(actions);messages.append(msg);
    }
    const report=s.screen==='staff' && s.staff.scope.kind==='checkpoint';
    const text=input(s.drafts.get(key)||'',report?'问 Sub-PM，谁在等这项交付？':s.screen==='staff'?'输入新需求，或在已有答复下选「补充条件」…':s.screen==='teacher'?'告诉我希望调整的标准，或给一个值得记住的范例…':configure?'描述目标、分工和确认节点…':'给'+title+'发消息…',3);
    text.id='member-input';text.dataset.persist=key;
    text.setAttribute('aria-label',text.placeholder);
    const sendBtn=btn('',()=>send(text.value),'square primary','send');
    sendBtn.setAttribute('aria-label','发送消息');
    const update=()=>{
      s.drafts.set(key,text.value);
      sendBtn.disabled=!text.value.trim()||turns.some(pending)||!current()?.model;
    };
    text.oninput=update;update();
    text.onkeydown=e=>{
      if (e.key==='Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229 && !matchMedia('(pointer: coarse)').matches){
        e.preventDefault();if (!sendBtn.disabled) sendBtn.click();
      }
    };
    const composer=box('thread-composer',text,box('line',btn(current()?.model||'请选择模型',settings,'subtle'),sendBtn));
    const back=s.screen==='staff' && s.staff.team?'flows':'teams';
    const leave=report?glyph('back','返回任务',()=>go('run',s.staff.scope.run)):
      glyph('back',back==='flows'?'返回流程':'返回团队',()=>go(back));
    const bar=box('thread-bar',leave,node('strong',title),
      !configure && person.id!=='pm' && btn('委派任务',()=>assign(person.id),'light','send'));
    return box('thread',bar,messages,composer);
  }
  function profile(p) {
    const owner=team();
    const pmView=p.id==='pm';
    const info=box('profile-head',avatar(p,'large'),node('h2',p.name),hint(p.duty));
    info.append(pmView ? btn('请助理设计流程',()=>design(false),'light','star') :
      btn('能力配置',()=>editMember(p),'light','edit'));
    const side=box('profile',info);
    if (!pmView) {
      info.append(btn('对话带教',()=>{close();go('teacher',p.id);},'subtle','star'),
        btn('邀请带教人',()=>a.mentor.invite(owner,p),'subtle','team'));
      side.append(node('h3','交付标准'),hint(p.standard),node('h3','工具和资料'),
        hint((p.tools.join('、')||'仅文字')+' · '+p.knowledge.length+' 份资料'));
      if (p.mentor) side.append(hint('带教人 · '+p.mentor));
    }
    const tasks=s.data.runs.filter(r=>r.team===owner.id && (pmView || r.flow.steps.some(x=>x.role===p.id))).reverse();
    side.append(node('h3','最近任务'));
    for (const r of tasks.slice(0,4)) side.append(btn(r.goal,()=>go('run',r.id),'recent','tasks'));
    if (!tasks.length) side.append(hint('尚无任务'));
    side.append(node('h3','最近产物'));
    const docs=a.tasks.artifacts().filter(row=>row.run.team===owner.id && (pmView || row.run.flow.steps[row.index].role===p.id));
    for (const row of docs.slice(0,3)) side.append(btn(row.title,()=>a.tasks.read(row),'recent','files'));
    if (!docs.length) side.append(hint('尚无产物'));
    side.append(hint('单聊只保留本成员最近四轮相关对话作为上下文。需要正式交付时，请委派任务。'),
      btn('清空单聊',()=>confirm('清空对话？','将清除这位成员的对话和相关草稿建议，不影响已有任务。','清空',
        ()=>act({action:'clear_thread',team:s.team,role:p.id}),true),'subtle'));
    return side;
  }
  function member() {
    const p=s.role==='pm'?pm:role(s.role);
    if (!p || !team()) return page();
    const content=chat(p,p.name,p.duty);
    content.firstChild.append(glyph('team','成员详情',()=>{
      const {content}=modal('工作详情');content.append(profile(p));
    }));
    return box('conversation',content,profile(p));
  }
  function teacher() {
    const p=role(s.role);
    if (!p) return page();
    const el=chat(p,'带教 · '+p.name,'用一条规则或例子说明你希望的工作方式。你可以先检查职责和交付标准的改动，再决定是否采用。');
    el.firstChild.append(btn('返回单聊',()=>go('member',p.id),'subtle'));
    return box('designer',el);
  }
  function designer() {
    const help=s.newTeam?'用一句话说清目标，管家会给出一份可以修改的团队与流程建议。':
      '描述要新增的角色或要调整的流程。已有的资料、项目权限和自动触发不会由模型修改。';
    return box('designer',chat(pm,s.newTeam?'一起组建团队':'完善'+(team()?.name||'团队'),help));
  }
  return {page,chat,member,designer,teacher,design,create,editTeam,editMember,memberLink,assign,mention,send};
}
