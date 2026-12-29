// Navigation and local-only Work state. The personal chat, ticket ledger and
// team scheduler keep independent revisions. No view stores the launch link.
'use strict';
function setupWork({$, node, request, refresh, disconnect, tab, current, ticket, settings}) {
  const main = $('main'), rail = $('#work-sidebar'), surface = $('#work-view');
  const dialog = $('#work-dialog'), toast = $('#work-toast');
  const empty = () => ({screen:'home', team:'', role:'', run:'', flow:'', mode:'board',
    search:'',fileSearch:'',filter:'',owner:'',scope:'',version:'current',newTeam:false,staff:null,ownersTeam:'',drafts:new Map(),data:null});
  const s = empty();
  let generation = 0, serial = 0, navigation = 0, timer, flashTimer, posting = false, portfolioKey = '', unavailable = '';
  const paths = {
    home:'M3 11 12 3l9 8v9H3z M9 20v-7h6v7',
    tasks:'M4 4h16v16H4z M4 9h16M10 9v11M15 9v6',
    files:'M3 5h7l2 3h9v12H3z M3 11h18',
    flows:'M3 3h7v6H3z M14 15h7v6h-7z M6 9v6q0 3 3 3h5 M10 6h5q3 0 3 3v6',
    projects:'M3 7h18v13H3z M8 7V4h8v3 M3 12h18m-10-1v3h2v-3',
    team:'M11 7a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0 M2 20v-2a5.5 5.5 0 0 1 11 0v2 M16 4a3.5 3.5 0 0 1 0 7 M17 14q5 0 5 6',
    plus:'M12 5v14M5 12h14', close:'M5 5l14 14M5 19 19 5', back:'M20 12H4m7-7-7 7 7 7',
    edit:'M4 16 16 4l4 4L8 20H4z M13 7l4 4', arrow:'M5 12h14m-6-6 6 6-6 6',
    play:'M6 4v16l13-8z', more:'M5 12h.1M12 12h.1M19 12h.1', check:'M4 12l5 5L20 6',
    download:'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4', search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6',
    star:'M12 2q1 9 10 10-9 1-10 10-1-9-10-10Q11 11 12 2', send:'M5 12 12 5l7 7M12 6v14',
    list:'M4 5h2m4 0h10M4 12h2m4 0h10M4 19h2m4 0h10',
    time:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0 M12 7v5l4 2',
    book:'M12 6Q8 3 3 5v14q5-2 9 1 4-3 9-1V5q-5-2-9 1v14',
  };
  function icon(name) {
    const item = document.createElementNS('http://www.w3.org/2000/svg','svg');
    const path = document.createElementNS(item.namespaceURI,'path');
    item.setAttribute('viewBox','0 0 24 24');
    item.setAttribute('aria-hidden','true');
    path.setAttribute('d',paths[name] || paths.star);
    item.append(path);
    return item;
  }
  const box = (cls,...children) => {
    const el = node('div',undefined,cls);
    el.append(...children.filter(x => x != null && x !== false));
    return el;
  };
  function btn(text,action,cls = '',symbol) {
    const b = node('button',undefined,'wb ' + cls);
    b.type = 'button';
    if (symbol) b.append(icon(symbol));
    if (text) b.append(node('span',text));
    b.onclick = event => {
      event.stopPropagation();
      Promise.resolve().then(() => action(event)).catch(e => warn(e.message));
    };
    return b;
  }
  function glyph(symbol,title,action) {
    const el = btn('',action,'square subtle',symbol);
    el.title = title;
    el.setAttribute('aria-label',title);
    return el;
  }
  const label = (name,el,note) => {
    const item = node('label',undefined,'wf');
    item.append(node('span',name),el);
    if (note) item.append(node('small',note));
    return item;
  };
  function input(value='',example='',lines=0) {
    const el = node(lines ? 'textarea' : 'input');
    el.value = value ?? '';
    el.placeholder = example;
    if (lines) el.rows = lines;
    el.autocomplete = 'off';
    return el;
  }
  function select(entries,value,description) {
    const el = node('select');
    el.setAttribute('aria-label',description);
    for (const [id,name] of entries) el.add(new Option(name,id));
    if (value != null && entries.some(([id]) => id === value)) el.value = value;
    return el;
  }
  function toggle(name,on=false) {
    const item = node('label',undefined,'tick');
    const el = node('input');
    el.type = 'checkbox';
    el.checked = on;
    item.append(el,node('span',name));
    return {item,el};
  }
  const uid = prefix => prefix + '-' + crypto.randomUUID().replaceAll('-','');
  const clone = value => structuredClone(value);
  const team = () => s.data?.teams.find(t => t.id === s.team);
  const role = id => team()?.roles.find(r => r.id === id);
  const date = when => new Date(when).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false});
  const heading = (title,desc,...actions) => box('work-heading',box('',node('h2',title),desc && node('p',desc)),box('work-actions',...actions));
  function avatar(p,extra='') {
    const name = p?.name || 'Kiana';
    const hash = Array.from(p?.id || '').reduce((a,c) => a*31+c.codePointAt(0) >>> 0,0);
    const el = node('span',undefined,'avatar tint' + hash%6 + ' ' + extra);
    if (p && p.id !== 'pm') el.textContent = Array.from(name)[0]; else el.append(icon('star'));
    el.title = name;
    return el;
  }
  function flash(text,bad=false) {
    clearTimeout(flashTimer);
    toast.textContent = text;
    toast.classList.toggle('bad',bad);
    toast.hidden = !text;
    flashTimer = setTimeout(() => { toast.hidden = true; },bad ? 6500 : 3200);
  }
  function warn(message) {
    if (!current()) return;
    const note = dialog.querySelector('.form-error');
    if (!dialog.open || !note) return flash(message || '操作未完成，请检查后再试。',true);
    note.textContent = message;
    note.hidden = false;
  }
  function close() {
    if (dialog.open) dialog.close();
    dialog.replaceChildren();
    dialog.className = 'wk';
  }
  dialog.oncancel = event => { event.preventDefault();close(); };
  function modal(title,wide=false) {
    navigation++;
    // A previous save notice must not look like approval of this draft.
    if (!toast.classList.contains('bad')) toast.hidden=true;
    const h = node('h2',title);
    h.id = 'work-dialog-title';
    const head = box('wd-head',h,glyph('close','关闭',close));
    const content = box('wd-body'), foot = box('wd-foot');
    const error = node('p',undefined,'form-error');
    error.hidden = true;
    error.setAttribute('role','alert');
    dialog.replaceChildren(head,content,error,foot);
    dialog.className = 'wk' + (wide ? ' wide' : '');
    dialog.dataset.revision=String(s.data?.revision);
    if (!dialog.open) dialog.showModal();
    return {content,foot,head};
  }
  function confirm(title,details,button,action,danger=false) {
    const {content,foot} = modal(title);
    content.append(typeof details==='string' ? node('p',details) : details);
    foot.append(btn('取消',close,'subtle'),btn(button,action,danger?'danger':'primary'));
  }
  function saveFile(name,body,type='text/markdown') {
    const a = node('a');
    a.download = name.replace(/[/\\:*?"<>|]/g,'_');
    a.href = URL.createObjectURL(new Blob([body],{type:type+';charset=utf-8'}));
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href),2000);
  }

  async function load() {
    if (!current()) return;
    const gen = generation, order = ++serial;
    clearTimeout(timer);
    try {
      const headers = s.data ? {'X-Work-Version':String(s.data.revision)} : {};
      const res = await request('work',null,headers);
      if (gen !== generation || order !== serial) return;
      if (res.status === 401) return disconnect();
      if (!res.ok) throw new Error();
      const data = await res.json();
      if (gen !== generation || order !== serial) return;
      const changed = !data.unchanged || s.data?.diagnostic !== data.diagnostic || unavailable ||
        JSON.stringify(s.data?.grants)!==JSON.stringify(data.grants);
      unavailable = '';
      if (data.unchanged) {s.data.diagnostic = data.diagnostic;s.data.grants=data.grants;}
      else s.data = data;
      if (!team()) {
        if (s.team && (['designer','member','teacher'].includes(s.screen) || s.screen==='staff' && s.staff?.team)) {
          s.screen='teams';s.role='';
        }
        s.team = s.data.teams[0]?.id || '';
      }
      if (changed) render();
    } catch {
      if (gen === generation && order === serial) {
        unavailable = '团队状态未同步。请刷新后核对。';
        drawNav();
      }
    } finally {
      if (gen === generation && order === serial && current()) {
        const busy = s.data?.turns.some(t => ['queued','working'].includes(t.state)) ||
          s.data?.runs.some(t => ['running','waiting'].includes(t.status));
        timer = setTimeout(load,document.hidden ? 9000 : busy ? 950 : 4500);
      }
    }
  }
  async function act(command,done) {
    if (!current() || !s.data) return;
    if (posting) return warn('上一次操作还在保存，请稍候。');
    const gen = generation, origin = navigation, form = dialog.firstElementChild;
    const sameView = () => origin === navigation && form === dialog.firstElementChild;
    const problemHere = message => sameView() ? warn(message) : flash(message,true);
    posting = true;
    dialog.setAttribute('aria-busy','true');
    try {
      // A review always targets the exact snapshot shown when its dialog opened.
      const revision=dialog.open && ['review','retry','follow_up','cancel','delete_team','delete_run','apply_proposal','create_flat','staff','refine_staff','clear_thread','rearm'].includes(command.action)
        ? Number(dialog.dataset.revision) : s.data.revision;
      const res = await request('work',{revision,command});
      if (gen !== generation) return;
      if (res.status === 401) return disconnect();
      if (!res.ok) {
        const problem = res.status===409 ? (await res.json()).problem :
          res.status===413 ? '内容过长，请减少资料或缩短输入。' : '请核对配置、收件人和操作字段。';
        if (gen !== generation) return;
        problemHere(problem);
        await load();
        return;
      }
      const {id} = await res.json();
      if (gen !== generation) return;
      // A later page or dialog belongs to the user. Refresh the data without
      // redirecting them when an earlier save finally completes.
      const active = sameView();
      if (active && form) close();
      await load();
      if (gen !== generation || !current()) return;
      if (active && origin === navigation) done?.(id);
      return true;
    } catch {
      if (gen === generation) problemHere('未确认操作结果。先刷新任务和对话，避免重复发起。');
    } finally {
      if (gen === generation) {
        posting = false;
        dialog.removeAttribute('aria-busy');
      }
    }
  }
  async function template(body,done) {
    if (!current() || !s.data) return;
    const gen=generation;
    try {
      const res=await request('work/template',body);
      if (gen!==generation) return;
      if (res.status===401) return disconnect();
      if (![200,409].includes(res.status)) return warn('模板文件无效或超出大小上限。');
      const data=await res.json();
      if (gen!==generation || !current()) return;
      if (data.problem) return warn(data.problem);
      done(data);
    } catch {
      if (gen===generation) warn('无法读取模板。请检查文件和工作台连接。');
    }
  }
  async function manage(command,done) {
    if (!current() || !s.data || posting) return warn('正在保存，请稍后再操作。');
    const gen=generation;
    const revision=dialog.open ? Number(dialog.dataset.revision) : s.data.revision;
    posting=true;
    dialog.setAttribute('aria-busy','true');
    try {
      const res=await request('work/grants',{revision,command});
      if (gen!==generation) return;
      if (res.status===401) return disconnect();
      const data=await res.json();
      if (gen!==generation) return;
      if (!res.ok) {
        warn(data.problem || '未保存，请核对协作权限。');
        await load();
        return;
      }
      close();
      if (current()) done?.(data);
      await load();
    } catch {
      if (gen===generation) warn('请先刷新协作邀请，核对操作结果。');
    } finally {
      if (gen===generation) {
        posting=false;dialog.removeAttribute('aria-busy');
      }
    }
  }
  function saveTeam(next,original,done) {
    if (original && JSON.stringify(s.data.teams.find(t=>t.id===original.id)) !== JSON.stringify(original)) {
      return warn('这份团队配置已在另一窗口修改。请复制草稿后重新打开。');
    }
    return act({action:'save_team',team:next},id => {
      s.team = id;
      flash('已保存团队配置');
      if (done) done(id); else render();
    });
  }
  const api = {s,$,node,box,btn,glyph,icon,avatar,label,input,select,toggle,uid,clone,date,heading,
    team,role,close,modal,confirm,warn,flash,saveFile,act,manage,template,saveTeam,go,render,refresh,current,ticket,settings};
  const teams = api.teams = workTeams(api);
  const flows = api.flows = workFlows(api);
  const tasks = api.tasks = workTasks(api);
  api.mentor = workMentor(api);
  api.starters = workStarters(api);
  api.pmp = workPmp(api);

  function navItem(title,symbol,active,action,badge) {
    const b = btn(title,action,'nav-link',symbol);
    b.title = title;
    b.setAttribute('aria-label',title);
    if (badge) b.setAttribute('aria-description',badge+' 项待处理');
    b.setAttribute('aria-current',String(active));
    if (badge) b.append(node('small',String(badge),'badge'));
    return b;
  }
  const taskScreen=()=>['tasks','owners','run'].includes(s.screen) ||
    s.screen==='staff' && s.staff?.scope.kind==='checkpoint';
  function drawNav() {
    rail.replaceChildren();
    $('#team-start').replaceChildren();
    if (!s.data) {
      rail.append(node('p',unavailable || '正在读取团队…','note'));
      return;
    }
    const t = team(), runs = s.data.runs;
    const todo = runs.filter(r => r.stages.some(p=>['review','failed'].includes(p.phase)) && r.status!=='cancelled');
    const choose = btn(t?.name || '我的团队',() => go('teams'),'team-switch','team');
    choose.title = '管理和切换团队';
    rail.append(box('switch-row',choose,glyph('plus','创建团队',teams.create)));
    const items = box('nav-items',
      navItem('私人管家','home',s.screen==='home',()=>tab(false)),
      navItem('任务总览','tasks',taskScreen(),()=>go('tasks'),todo.length),
      navItem('产物空间','files',s.screen==='files',()=>go('files')),
      navItem('Agent Flow','flows',s.screen==='flows',()=>go('flows')),
      navItem('项目进展','projects',s.screen==='projects',()=>tab(true)));
    rail.append(items);
    const list = box('roster');
    if (t) {
      list.append(box('nav-title',node('span','团队成员  ' + t.roles.length),glyph('plus','创建成员',()=>teams.editMember())));
      list.append(teams.memberLink({id:'pm',name:'团队助理'}));
      for (const p of t.roles) list.append(teams.memberLink(p));
      list.append(btn('添加成员',()=>teams.editMember(),'subtle add-member','plus'));
    } else {
      list.append(box('empty-team',icon('team'),node('strong','组建你的团队'),
        node('p','安排分工，让成员并行交付，关键步骤交给你确认。'),btn('创建团队',teams.create,'primary','plus')));
    }
    rail.append(list);
    const issue = unavailable || s.data.diagnostic;
    if (issue) rail.append(node('p',issue,'issue'));
    rail.append(navItem('团队管理','team',s.screen==='teams',()=>go('teams'),
      s.data.grants?.filter(g=>g.suggestion).length));
    $('#mention').hidden = !t;
    const start = $('#team-start');
    if (t) {
      const first = t.flows[0];
      start.append(btn(t.name+' · 团队助理',()=>go('member','pm'),'subtle','star'));
      if (first) start.append(btn('运行'+first.name,()=>flows.start(first),'subtle','play'));
    } else {
      start.append(btn('和我一起组建团队',teams.create,'subtle','team'));
    }
    start.append(btn('PMP 组队',()=>api.pmp.create(),'subtle','flows'));
  }
  function home(projects) {
    navigation++;
    s.screen = projects ? 'projects' : 'home';
    surface.hidden = true;
    surface.replaceChildren();
    main.classList.remove('in-work');
    $('#work-tab').setAttribute('aria-pressed','false');
    $('#tasks-tab').setAttribute('aria-pressed','false');
    drawNav();
  }
  function go(screen,key) {
    if (!s.data) return;
    navigation++;
    if (screen==='member') s.role=key;
    if (screen==='run') {
      s.run=key;
      const target=s.data.runs.find(r=>r.id===key)?.team;
      if (s.team!==target && s.data.teams.some(t=>t.id===target)) {
        s.team=target;
        s.role=s.fileSearch='';
      }
    }
    if (screen==='tasks' && s.screen!=='run') {
      s.search='';s.filter='';s.owner='';s.scope='';
    }
    s.screen=screen;
    surface.scrollTop = 0;
    render();
  }
  function render() {
    if (!current() || !s.data) return;
    drawNav();
    if (['home','projects'].includes(s.screen)) return;
    main.classList.add('in-work');
    surface.hidden=false;
    for (const id of ['chat','projects','work','tasks']) {
      const selected = taskScreen() ? 'tasks' : 'work';
      $('#'+id+'-tab').setAttribute('aria-pressed',String(id===selected));
    }
    const focus = document.activeElement;
    const name = surface.contains(focus) && focus.dataset.persist;
    const selection = name ? [focus.selectionStart,focus.selectionEnd] : null;
    const scrolling = surface.querySelector('.messages');
    const scroll = scrolling && scrolling.scrollHeight-scrolling.scrollTop-scrolling.clientHeight>40 ? scrolling.scrollTop : null;
    const page = ({teams:teams.page,member:teams.member,designer:teams.designer,teacher:teams.teacher,flows:flows.page,
      tasks:tasks.page,run:tasks.run,files:tasks.files,staff:api.pmp.page,owners:api.pmp.owners})[s.screen];
    surface.dataset.page = s.screen;
    surface.replaceChildren(page ? page() : teams.page());
    if (name) {
      const next = Array.from(surface.querySelectorAll('[data-persist]')).find(el=>el.dataset.persist===name);
      if (next) {
        next.focus({preventScroll:true});
        if (next.setSelectionRange) next.setSelectionRange(...selection);
      }
    }
    const chat = surface.querySelector('.messages');
    if (chat) chat.scrollTop=scroll ?? chat.scrollHeight;
  }
  function reset() {
    generation++;serial++;
    clearTimeout(timer);clearTimeout(flashTimer);
    close();
    posting=false;
    dialog.removeAttribute('aria-busy');
    unavailable=portfolioKey='';
    Object.assign(s,empty());
    surface.replaceChildren();
    surface.hidden=toast.hidden=true;
    toast.textContent='';
    $('#team-start').replaceChildren();
    $('#mention').hidden=true;
    rail.replaceChildren();
    main.classList.remove('in-work');
  }
  function update(next) {
    const hash = JSON.stringify(next.portfolio.tickets.map(t=>[t.id,t.state,t.updatedAtMs,t.outdated]));
    if (portfolioKey!==hash && s.data && ['tasks','run','teams','staff'].includes(s.screen)) render();
    portfolioKey=hash;
    load();
  }
  function address(t,role,message,original) {
    const key=JSON.stringify([t.id,role,false]);
    // Opening a task or a qualified mention switches this client only.
    // Do not replace a partially written message in the destination chat.
    const draft=s.drafts.get(key);
    if (t.id!==s.team) s.fileSearch='';
    s.team=t.id;
    go('member',role);
    if (!message) return true;
    if (!draft || draft===message) {teams.send(message);return true;}
    if (current()?.model) {
      act({action:'talk',team:t.id,role,input:message}).then(saved=>{
        if (!saved) return;
        const home=$('#composer textarea');
        if (home.value.trim()===original) {home.value='';home.dispatchEvent(new Event('input'));}
      });
    } else warn('请先选择模型。两处草稿都已保留。');
    return 'hold';
  }

  function routeMessage(text) {
    const staffing=/^\/pmp(?:\s|$)/.test(text) || s.data?.pmpRequests?.some(prefix=>text.startsWith(prefix));
    const design=/^(帮我组建|组建团队|创建团队|新建团队|帮我组个)/.test(text);
    const delegate=/^(请团队|让团队|交给团队)/.test(text) || (team() &&
      ['请','让'].some(prefix=>text.startsWith(prefix+team().name)));
    if (!staffing && !design && !delegate && !text.startsWith('@')) return false;
    if (!s.data || posting || unavailable) {
      warn('工作状态正在同步。草稿未发送，请稍后再试。');
      return 'hold';
    }
    if (staffing) {
      if (text==='/pmp skills') api.pmp.skills();
      else api.pmp.create(text.replace(/^\/pmp(?:\s|$)/,'').trim());
      return true;
    }
    if (design) {
      teams.design(true,text);
      return true;
    }
    if (delegate) {
      if (!team()) {teams.design(true,text);return true;}
      return address(team(),'pm',text,text);
    }
    const target = [{id:'pm',name:'团队助理'},{id:'pm',name:'pm'},...(team()?.roles||[])].sort((a,b)=>b.name.length-a.name.length)
      .find(p=>text.startsWith('@'+p.name) && (!text.slice(p.name.length+1) || /^\s/.test(text.slice(p.name.length+1))));
    const named=[];
    let qualified=false;
    for (const t of s.data.teams) {
      const prefix='@'+t.name+'/';
      if (!text.startsWith(prefix)) continue;
      qualified=true;
      const rest=text.slice(prefix.length);
      for (const p of [{id:'pm',name:'团队助理'},{id:'pm',name:'pm'},...t.roles]) {
        const tail=rest.slice(p.name.length);
        if (rest.startsWith(p.name) && (!tail || /^\s/.test(tail))) named.push([t,p.id,tail.trim()]);
      }
    }
    if (named.length>1 || named.length && target) {
      warn('有多个匹配的收件人。请先切换团队，再打开成员对话。');
      return 'hold';
    }
    if (named.length) return address(...named[0],text);
    if (qualified || !target || !team()) {
      warn('找不到收件人。请用 @成员名 或 @团队名/成员名，在名字后加空格再发送。');
      return 'hold';
    }
    const message = text.slice(target.name.length+1).trim();
    return address(team(),target.id,message,text);
  }
  matchMedia('(max-width:620px)').addEventListener('change',render);
  $('#work-tab').onclick=()=>go('teams');
  $('#tasks-tab').onclick=()=>go('tasks');
  $('#mention').onclick=teams.mention;
  return {reset,update,home,routeMessage,openRun:id=>go('run',id)};
}
