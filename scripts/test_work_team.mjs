// Local streaming provider, isolated profile and real Work host. No user keys.
import assert from 'node:assert/strict';
import test from 'node:test';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {fixture, textContent} from './personal_desk_fixture.mjs';
import {board,act,wait} from './work_team_fixture.mjs';

test('one Work board across the CLI, tabs and restarts, with real parallel role handoffs',async t=>{
  let active=0, max=0;
  const app = await fixture(t,async request=>{
    ++active;max=Math.max(max,active);
    await delay(200);
    --active;
    const msg=textContent(request);
    assert.equal(request.tools?.length ?? 0,0);
    if (msg.includes('PERSONAL_PRIVATE')) return 'PRIVATE_ANSWER';
    if (msg.includes('DM_VALUE')) return 'DM_PRIVATE_REPLY';
    if (msg.includes('TEAM_PRIVATE_KNOWLEDGE')) return 'ROUTE_NOTE';
    assert.doesNotMatch(msg,/PERSONAL_PRIVATE|DM_VALUE|PRIVATE_ANSWER|DM_PRIVATE_REPLY/);
    return msg.includes('ROUTE_NOTE') ? 'FINAL_PLAN' : 'BUDGET_NOTE';
  });
  await app.cli('team','new','personal');
  const web=await app.open();
  const first=await board(web);
  assert.equal(first.teams.length,1);
  assert.equal(first.templates.length,3);
  assert.ok(!('profile' in first));
  assert.equal((await web.query('/api/work',{headers:{}})).status,401);
  assert.equal((await web.post('work',{},'https://example.invalid')).status,403);
  const team=first.teams[0];
  team.roles[0].knowledge.push({name:'map',text:'TEAM_PRIVATE_KNOWLEDGE'});
  await act(web,{action:'save_team',team});
  assert.equal((await web.post('work',{revision:first.revision,command:{action:'delete_team',team:team.id}})).status,409);
  await act(web,{action:'talk',team:team.id,role:'plan',input:'DM_VALUE'});
  let snap=await wait(web,b=>b.turns[0]?.state==='done');
  assert.equal(snap.turns[0].answer,'DM_PRIVATE_REPLY');
  const run=await act(web,{action:'start',team:team.id,flow:'main',goal:'WEEKEND'});
  snap=await wait(web,b=>b.runs[0]?.stages[2].phase==='review');
  assert.ok(max>=2);
  assert.equal(snap.runs[0].stages[2].deliveries[0].text,'FINAL_PLAN');
  const last=textContent(app.requests.at(-1));
  assert.match(last,/BUDGET_NOTE/);
  assert.match(last,/ROUTE_NOTE/);
  assert.doesNotMatch(last,/TEAM_PRIVATE_KNOWLEDGE|DM_PRIVATE_REPLY|DM_VALUE/);
  await app.close();
  const after=JSON.parse(await app.cli('team','--json'));
  assert.equal(after.runs[0].status,'waiting');
  const reopened=await app.open();
  await act(reopened,{action:'review',run,step:'list',approve:false,target:'plan',feedback:'RAIN'});
  snap=await wait(reopened,b=>b.runs[0].stages[2].phase==='review');
  assert.deepEqual(snap.runs[0].stages.map(x=>x.attempt),[2,1,2]);
  assert.equal(snap.runs[0].stages[0].deliveries[0].superseded,true);
  await act(reopened,{action:'review',run,step:'list',approve:true,edited:'OWNER_EDIT'});
  assert.equal((await board(reopened)).runs[0].status,'completed');
  assert.match(await app.cli('team','show',run),/OWNER_EDIT/);
  const next={action:'follow_up',run,step:'list',attempt:2,flow:'main',goal:'FOLLOW_UP'};
  for(const bad of [{attempt:1},{role:'plan'},{team:'other'},{text:'FAKE_TEXT'}]) {
    const {revision}=await board(reopened);
    assert.ok([400,409].includes((await reopened.post('work',{revision,command:{...next,...bad}})).status));
  }
  const previous=app.requests.length;
  const again=await act(reopened,next);
  snap=await wait(reopened,b=>b.runs[1]?.stages[2].phase==='review');
  assert.equal(snap.runs[1].id,again);
  assert.equal(snap.runs[1].source.text,'OWNER_EDIT');
  assert.equal(app.requests.length-previous,3);
  for (const request of app.requests.slice(previous,previous+2)) {
    assert.match(textContent(request),/OWNER_EDIT/);
    assert.doesNotMatch(textContent(request),/FINAL_PLAN|RAIN|DM_PRIVATE_REPLY|WEEKEND/);
  }
  assert.doesNotMatch(textContent(app.requests.at(-1)),/OWNER_EDIT/);
  await act(reopened,{action:'delete_run',run});
  assert.equal((await board(reopened)).runs[0].source.text,'OWNER_EDIT');
});

test('document to real Work to report, with a pinned role ceiling and independent project acceptance',async t=>{
  const app=await fixture(t,request=>{
    const names=request.tools?.map(t=>t.function.name) ?? [];
    if (names.includes('read')) {
      assert.deepEqual(names,['read']);
      assert.match(textContent(request),/UPSTREAM_DOCUMENT/);
      if (!request.messages.some(m=>m.role==='tool')) return {name:'read',args:{path:'README.md'}};
      return 'PRIVATE_PROJECT_RESULT';
    }
    const body=textContent(request);
    if (body.includes('Kiana Work') && body.includes('Fulfill only this step')) {
      return body.includes('验收通过') ? 'RELEASE_NOTE' : 'UPSTREAM_DOCUMENT';
    }
    return JSON.stringify({action:'dispatch',steps:['核对说明']});
  });
  await app.initProject();
  await app.cli('link','gallery');
  const web=await app.open();
  const team=(await board(web)).templates[0];
  team.projects=['gallery'];
  team.roles[0].tools=['read'];
  team.flows[0].steps=[
    {id:'prep',name:'分析',role:'qa',instruction:'提出要检查的一项信息'},
    {id:'site',name:'核对',role:'product',instruction:'Read README.md',after:['prep'],
      project:'gallery',checks:['file:README.md exists']},
    {id:'report',name:'确认',role:'qa',instruction:'只汇报独立检查是否成功。',after:['site']},
  ];
  await act(web,{action:'save_team',team});
  await act(web,{action:'start',team:team.id,flow:'main',goal:'Read project documentation'});
  let state=await wait(web,b=>b.runs[0]?.stages[1]?.problem==='待项目接单');
  const ticket=state.runs[0].stages[1].ticket;
  const query=await web.read();
  assert.equal(query.portfolio.tickets[0].id,ticket);
  assert.deepEqual(query.portfolio.tickets[0].assignment.tools,['read']);
  assert.equal(state.runs[0].stages[2].attempt,0);
  const changed=structuredClone(team);
  changed.roles[0].tools.push('write','bash');
  await act(web,{action:'save_team',team:changed});
  const taken=await app.cli('take',ticket);
  assert.match(taken,/accepted/);
  state=await wait(web,b=>b.runs[0]?.status==='completed');
  const run=state.runs[0];
  assert.equal(run.stages[1].deliveries[0].decision,'accepted');
  assert.match(run.stages[1].deliveries[0].text,/验收通过/);
  assert.equal(run.stages[2].deliveries[0].text,'RELEASE_NOTE');
  assert.doesNotMatch(JSON.stringify(state),/PRIVATE_PROJECT_RESULT|PRIVATE_REPO_CONTENT/);
  assert.doesNotMatch(textContent(app.requests.at(-1)),/PRIVATE_PROJECT_RESULT|PRIVATE_REPO_CONTENT|UPSTREAM_DOCUMENT/);
  assert.match(await app.cli('result',ticket),/PRIVATE_PROJECT_RESULT/);
});

async function manage(web,command,status=200) {
  const {revision}=await board(web);
  const res=await web.post('work/grants',{revision,command});
  const text=await res.text();
  assert.equal(res.status,status,res.ok ? 'unexpected success':text);
  if (res.ok) return JSON.parse(text);
}

function visitor(web,secret) {
  return (payload,path='/api/work/shared',origin=web.origin)=>{
    const headers={authorization:'Bearer '+secret,origin,'content-type':'application/json'};
    return web.query(path,{headers,...(payload?{method:'POST',body:JSON.stringify(payload)}:{})});
  };
}

test('mentoring is limited to a single suggestion, reviewed by the owner and bound to the selected member',async t=>{
  const app=await fixture(t);
  const web=await app.open();
  const team=(await board(web)).templates[0];
  team.brief='HIDDEN_BRIEF';
  team.roles[0].knowledge=[{name:'private',text:'ROLE_LIBRARY'}];
  team.roles[0].tools=['read'];
  await act(web,{action:'save_team',team});
  const create={action:'create',team:team.id,kind:'mentor',target:team.roles[0].id,label:'周老师',uses:1};
  const inv=await manage(web,create);
  const guest=visitor(web,inv.secret);
  for (const route of ['/api/work','/api/desk','/api/settings','/api/agenda','/api/memory','/api/outbox']) {
    assert.equal((await guest(undefined,route)).status,401);
  }
  assert.equal((await guest({action:'suggest'},'/api/work/grants')).status,401);
  assert.equal((await guest({},undefined,'https://example.invalid')).status,403);
  assert.equal((await guest(undefined,'/api/work/shared?secret=forbidden')).status,403);
  assert.equal((await web.query('/api/work/shared')).status,401);
  const preview=await (await guest()).json();
  assert.deepEqual(Object.keys(preview).sort(),['duty','kind','label','remaining','seconds','standard','title']);
  assert.doesNotMatch(JSON.stringify(preview),/HIDDEN_BRIEF|ROLE_LIBRARY|交互设计师|read/);
  assert.equal(preview.title,team.roles[0].name);
  const lesson={duty:'识别用户首要问题',standard:'至少三个可复现的验收场景',resource:{name:'例子',text:'拒绝输入时需指出明确原因'}};
  for (const bad of [
    {action:'start',requestId:crypto.randomUUID(),goal:'bad'},
    {action:'suggest',lesson:{...lesson,tools:['write']}},
    {action:'suggest',lesson:{...lesson,duty:'\u0000'}},
    {action:'suggest',lesson,target:'qa'},
  ]) assert.equal((await guest(bad)).status,409);
  assert.equal((await guest({action:'suggest',lesson})).status,200);
  assert.equal((await guest({action:'suggest',lesson})).status,409);
  const snapshot=await board(web);
  assert.equal(snapshot.teams[0].roles[0].duty,team.roles[0].duty);
  assert.ok(!JSON.stringify(snapshot).includes(inv.secret));
  const suggestion=snapshot.grants[0].suggestion;
  assert.deepEqual(suggestion.lesson,lesson);
  const decide={action:'decide',id:inv.id,submission:suggestion.id,accept:true};
  await manage(web,{...decide,submission:'missing'},409);
  await manage(web,decide);
  const result=(await board(web)).teams[0];
  assert.deepEqual(result.roles[0],{...team.roles[0],duty:lesson.duty,standard:lesson.standard,
    mentor:'周老师',knowledge:[...team.roles[0].knowledge,lesson.resource]});
  assert.deepEqual(result.roles.slice(1),team.roles.slice(1));
  assert.equal((await guest()).status,401);
  const visible=await manage(web,{...create,includeKnowledge:true});
  const second=visitor(web,visible.secret);
  assert.equal((await (await second()).json()).knowledge[0].text,'ROLE_LIBRARY');
  result.name+=' 更新';
  await act(web,{action:'save_team',team:result});
  assert.equal((await second()).status,401);
  assert.equal(app.requests.length,0);
});

test('a limited invitation has no project access, is idempotent, and can only read explicitly released text',async t=>{
  const app=await fixture(t,()=> 'MODEL_TEXT');
  await app.initProject();
  await app.cli('link','gallery');
  const web=await app.open();
  const team=(await board(web)).templates[2];
  team.roles[0].knowledge=[{name:'doc',text:'UNSHARED_DOC'}];
  team.projects=['gallery'];team.roles[0].tools=['read'];
  team.flows.push({...structuredClone(team.flows[0]),id:'timed',name:'定时',trigger:{kind:'daily',at:'00:00'}});
  team.flows.push({id:'site',name:'检查项目',goal:'现场',steps:[{id:'inspect',role:team.roles[0].id,
    name:'核对',instruction:'读取 README.md',project:'gallery',checks:['file:README.md exists']}]});
  await act(web,{action:'save_team',team});
  const create={action:'create',kind:'flow',team:team.id,target:'main',uses:1,label:'林同学'};
  for (const bad of [{target:'timed'},{target:'site'},{uses:0},{uses:4},{includeKnowledge:true}])
    await manage(web,{...create,...bad},409);
  const {secret,id}=await manage(web,create);
  const guest=visitor(web,secret);
  const other=visitor(web,(await manage(web,{...create,label:'李同学'})).secret);
  assert.doesNotMatch(JSON.stringify(await (await guest()).json()),/UNSHARED_DOC|gallery|检查项目|read/);
  const ask={action:'start',requestId:crypto.randomUUID(),goal:'SHARED_TASK'};
  assert.equal((await guest({...ask,target:'site'})).status,409);
  assert.equal((await guest(ask)).status,200);
  assert.equal((await (await guest(ask)).json()).duplicate,true);
  assert.equal((await guest({...ask,requestId:crypto.randomUUID()})).status,409);
  const snap=await wait(web,b=>b.runs[0]?.status==='waiting');
  assert.equal(snap.runs.length,1);
  assert.match(snap.runs[0].origin,/林同学/);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  assert.doesNotMatch(JSON.stringify(await (await other()).json()),/SHARED_TASK/);
  const run=snap.runs[0].id;
  const release={action:'release',id,run,step:'list'};
  await manage(web,release,409);
  assert.equal((await guest({action:'review',run,step:'list',approve:true})).status,409);
  await act(web,{action:'review',run,step:'list',approve:true,edited:'FINAL_PUBLIC'});
  assert.doesNotMatch(JSON.stringify(await (await guest()).json()),/MODEL_TEXT|FINAL_PUBLIC/);
  await manage(web,release);
  const finished=await (await guest()).json();
  assert.equal(finished.runs[0].output.text,'FINAL_PUBLIC');
  assert.doesNotMatch(JSON.stringify(finished),/UNSHARED_DOC|MODEL_TEXT/);
  assert.doesNotMatch(JSON.stringify(await (await other()).json()),/SHARED_TASK|FINAL_PUBLIC/);
  await manage(web,{...release,step:''});
  assert.equal((await (await guest()).json()).runs[0].output,null);
  await manage(web,{action:'revoke',id});
  assert.equal((await guest()).status,401);
  await app.close();
  const next=await app.open();
  assert.deepEqual((await board(next)).grants,[]);
  assert.equal((await visitor(next,secret)()).status,401);
});


test('design, coach and route are separate proposals with bounded authority and explicit adoption',async t=>{
  const spec={id:'shared',name:'阅读小组',brief:'一起读书',
    roles:[{id:'reader',name:'读者',duty:'读书',standard:'找出三个要点'}],
    flows:[{id:'read',name:'阅读',goal:'整理总结',steps:[{id:'notes',name:'书评',role:'reader',instruction:'写书评',review:true}]}]};
  const lesson={reply:'我建议补充引文出处。',duty:'阅读并标注页码',standard:'注明书名和版本',resource:{name:'出处',text:'LESSON_SECRET'}};
  const app=await fixture(t,request=>{
    const msg=textContent(request);
    assert.equal(request.tools?.length??0,0);
    if (msg.includes('BAD_DESIGN')) {
      const proposal=structuredClone(spec);
      proposal.roles[0].tools=['bash'];
      return JSON.stringify({reply:'越界建议',proposal});
    }
    if (msg.includes('PLEASE_DESIGN')) return JSON.stringify({reply:'先读后写',proposal:spec});
    if (msg.includes('PLEASE_TEACH')) return JSON.stringify(lesson);
    if (msg.includes('TEAM_ASSIGN')) return JSON.stringify({reply:'单次任务',suggestion:{role:'reader',goal:'书目'}});
    if (msg.includes('TEAM_PLAN')) return JSON.stringify({reply:'适合阅读',suggestion:{flow:'read',goal:'书评'}});
    if (msg.includes('work-teams')) return '只读进展';
    return 'DM_REPLY';
  });
  const web=await app.open();
  async function talk(team,role,input,configure=false,expected='done') {
    const id=await act(web,{action:'talk',role,team,input,configure});
    const result=await wait(web,b=>b.turns.find(t=>t.id===id)?.state===expected);
    return result.turns.find(t=>t.id===id);
  }
  const bad=await talk('','pm','BAD_DESIGN',true,'failed');
  assert.match(bad.answer,/工具/);
  const design=await talk('','pm','PLEASE_DESIGN',true);
  assert.equal(design.proposal.name,spec.name);
  assert.notEqual(design.proposal.id,spec.id);
  assert.equal((await board(web)).teams.length,0);
  const team=await act(web,{action:'apply_proposal',turn:design.id});
  await talk(team,'reader','PRIVATE_CHAT');
  const coach=await talk(team,'reader','PLEASE_TEACH',true);
  assert.doesNotMatch(textContent(app.requests.at(-1)),/PRIVATE_CHAT|DM_REPLY/);
  assert.equal(coach.proposal.roles[0].knowledge[0].text,'LESSON_SECRET');
  assert.equal((await board(web)).teams[0].roles[0].knowledge.length,0);
  const askRun=await web.post('work',{revision:(await board(web)).revision,
    command:{action:'apply_proposal',turn:coach.id,flow:'read'}});
  assert.equal(askRun.status,409);
  await act(web,{action:'apply_proposal',turn:coach.id});
  await talk(team,'reader','RECALL');
  const recall=textContent(app.requests.at(-1));
  assert.match(recall,/LESSON_SECRET/);
  assert.doesNotMatch(recall,/PLEASE_TEACH|PRIVATE_CHAT/);
  const first=await talk(team,'pm','TEAM_PLAN');
  assert.equal(first.suggestion.flow,'read');
  const second=await talk(team,'pm','TEAM_ASSIGN');
  assert.equal(second.suggestion.role,'reader');
  assert.doesNotMatch(textContent(app.requests.at(-1)),/PRIVATE_CHAT|LESSON_SECRET|RECALL/);
  assert.equal((await board(web)).runs.length,0);
  const run=await act(web,{action:'start',team,flow:'read',goal:'PERSONAL_GOAL'});
  await wait(web,b=>b.runs.find(r=>r.id===run)?.status==='waiting');
  const res=await web.post('turn',{revision:(await web.read()).revision,text:'团队进展'});
  assert.equal(res.status,202);
  await web.idle();
  const summary=textContent(app.requests.at(-1));
  assert.match(summary,/work-teams/);
  assert.match(summary,/阅读小组/);
  assert.match(summary,/waiting/);
  assert.doesNotMatch(summary,/PERSONAL_GOAL|LESSON_SECRET|DM_REPLY|PRIVATE_CHAT/);

  // A second name with a space must not select the first group by prefix.
  const secondTeam=await act(web,{action:'save_team',team:{...spec,id:'east',name:'阅读小组 东区'}});
  const secondRun=await act(web,{action:'start',team:secondTeam,flow:'read',goal:'EAST_PRIVATE'});
  await wait(web,b=>b.runs.find(r=>r.id===secondRun)?.status==='waiting');
  const progress=async text=>{
    const result=await web.post('turn',{revision:(await web.read()).revision,text});
    assert.equal(result.status,202);
    await web.idle();
    return textContent(app.requests.at(-1));
  };
  const eastern=await progress('团队进展 阅读小组 东区？');
  assert.ok(eastern.includes(secondRun));
  assert.ok(!eastern.includes(run));
  assert.doesNotMatch(eastern,/PERSONAL_GOAL|LESSON_SECRET|EAST_PRIVATE/);
  const unresolved=await progress('团队进展 阅读小组 未知');
  assert.match(unresolved,/specify_exact_team_or_task_id/);
  assert.ok(!unresolved.includes(secondRun) && !unresolved.includes(run));
});

test('automatic review revises only the target then waits for a human',async t=>{
  let drafts=0, reviews=0;
  const app=await fixture(t,request=>{
    const msg=textContent(request);
    if (msg.includes('Act as the assigned reviewer')) {
      return JSON.stringify(++reviews===1?{decision:'revise',text:'THE_REASON'}:{decision:'pass',text:'FINAL_REVIEW'});
    }
    if (msg.includes('撰写初稿')) {
      if (++drafts===2) {assert.match(msg,/THE_REASON/);assert.match(msg,/FIRST_ATTEMPT/);}
      return drafts===1?'FIRST_ATTEMPT':'SECOND_ATTEMPT';
    }
    return 'BRIEF_ONLY';
  });
  const web=await app.open();
  const team=(await board(web)).templates[1];
  await act(web,{action:'save_team',team});
  const run=await act(web,{action:'start',team:team.id,flow:'main'});
  const r=(await wait(web,b=>b.runs[0]?.status==='waiting')).runs[0];
  assert.deepEqual(r.stages.map(s=>s.attempt),[1,2,2]);
  assert.equal(r.stages[2].deliveries[0].superseded,true);
  assert.equal(r.stages[2].deliveries[1].text,'FINAL_REVIEW');
  assert.equal(r.stages[2].phase,'review');
  await act(web,{action:'review',run,step:'review',approve:true});
  assert.equal((await board(web)).runs[0].status,'completed');
});

test('stopping jobs and closing the host cannot revive old model outputs',async t=>{
  const app=await fixture(t,()=> 'LATE_ANSWER');
  const web=await app.open();
  const team=(await board(web)).templates[0];
  await act(web,{action:'save_team',team});
  const direct={action:'assign',team:team.id,role:'product',goal:'SLOW_TURN'};
  const first=await act(web,direct);
  await wait(web,b=>b.runs[0]?.stages[0].phase==='working');
  await act(web,{action:'cancel',run:first});
  const second=await act(web,direct);
  await wait(web,b=>b.runs[1]?.stages[0].phase==='working');
  await app.close();
  const next=await app.open();
  const b=await board(next);
  assert.equal(b.runs[0].status,'cancelled');
  assert.equal(b.runs[1].status,'failed');
  assert.match(b.runs[1].stages[0].problem,/未自动重跑/);
  assert.equal(b.runs[1].stages[0].attempt,1);
  await act(next,{action:'retry',run:second,step:'task'});
  const now=await wait(next,b=>b.runs[1].status==='completed');
  assert.equal(now.runs[1].stages[0].attempt,2);
  assert.equal(now.runs[1].stages[0].deliveries.length,1);
  assert.deepEqual(now.runs[0].stages[0].deliveries,[]);
});


test('a receipt trigger skips the backlog and internal handoffs, then fires once for the next ordinary acceptance',async t=>{
  const app=await fixture(t,request=>{
    if (request.tools?.some(t=>t.function.name==='read')) {
      if (!request.messages.some(m=>m.role==='tool')) return {name:'read',args:{path:'README.md'}};
      return 'PROJECT_BODY';
    }
    if (textContent(request).includes('Fulfill only this step')) return 'INBOX_SUMMARY';
    return JSON.stringify({action:'dispatch',steps:['核对']});
  });
  await app.initProject();
  await app.cli('link','gallery');
  async function external(goal) {
    await app.cli('dispatch','gallery',goal,'--accept','file:README.md exists');
    const ticket=JSON.parse(await app.cli('portfolio','--json')).tickets.find(x=>x.objective===goal);
    await app.cli('take',ticket.id);
    return ticket.id;
  }
  const past=await external('earlier check');
  const web=await app.open();
  const team=(await board(web)).templates[0];
  team.projects=['gallery'];
  team.roles[0].tools=['read'];
  team.flows[0].trigger={kind:'accepted',project:'gallery'};
  team.flows[0].steps=[{id:'summary',name:'汇报',role:'qa',instruction:'只根据回执做总结。'}];
  await act(web,{action:'save_team',team});
  const internal=await act(web,{action:'assign',role:'product',team:team.id,goal:'internal check',
    project:'gallery',checks:['file:README.md exists']});
  const pending=await wait(web,b=>b.runs.find(r=>r.id===internal)?.stages[0].problem==='待项目接单');
  const owned=pending.runs.find(r=>r.id===internal).stages[0].ticket;
  await app.cli('take',owned);
  await wait(web,b=>b.runs.find(r=>r.id===internal)?.status==='completed');
  const next=await external('latest check');
  const b=await wait(web,b=>b.runs.some(r=>r.origin.includes(next)&&r.status==='completed'));
  assert.equal(b.runs.length,2);
  assert.equal(b.runs.some(r=>r.origin.includes(past)||r.origin.includes(owned)),false);
  assert.doesNotMatch(JSON.stringify(b.runs),/PROJECT_BODY/);
  await app.close();
  const fresh=await app.open();
  await delay(3300);
  assert.equal((await board(fresh)).runs.length,2);
});


test('project starter needs owner approval before queueing, then produces independently verified files',async t=>{
  const app=await fixture(t,request=>{
    const msg=textContent(request);
    const names=request.tools?.map(p=>p.function.name)??[];
    if (names.includes('write')) {
      assert.ok(!names.includes('bash'));
      assert.match(msg,/CUSTOM_PLAN/);
      return request.messages.some(m=>m.role==='tool')?'PRIVATE_ENGINEER_REPLY':
        {name:'write',args:{path:'report.json',content:'{"ready":true}'}};
    }
    if (msg.includes('Fulfill only this step')) return msg.includes('验收通过')?'DELIVERY_SUMMARY':'SCOPE_DRAFT';
    return JSON.stringify({action:'dispatch',steps:['写入用户确认的交付文件']});
  });
  await app.initProject();
  await app.cli('link','gallery');
  const goal='按约定输出 report.json';
  await app.cli('team','delivery','gallery',goal,'--write','--name','工程组','--accept','file:report.json json-exact:{"ready":true}');
  const web=await app.open();
  const team=(await board(web)).teams[0];
  assert.equal(team.name,'工程组');
  assert.equal(team.flows.length,1);
  assert.equal(team.flows[0].steps[1].project,'gallery');
  assert.deepEqual(team.roles[1].tools,['read','ls','find','grep','edit','write']);
  const run=await act(web,{action:'start',team:team.id,flow:team.flows[0].id});
  await wait(web,b=>b.runs[0]?.stages[0].phase==='review');
  assert.equal((await web.read()).portfolio.tickets.length,0);
  await act(web,{action:'review',run,step:'plan',approve:true,edited:'CUSTOM_PLAN'});
  const {ticket}= (await wait(web,b=>b.runs[0]?.stages[1].problem==='待项目接单')).runs[0].stages[1];
  await app.cli('take',ticket,'--permission-mode','default','--allow','Write(./report.json)');
  const file=JSON.parse(await readFile(join(app.cwd,'report.json'),'utf8'));
  assert.deepEqual(file,{ready:true});
  const b=await wait(web,b=>b.runs[0].stages[2].phase==='review');
  assert.doesNotMatch(JSON.stringify(b),/PRIVATE_ENGINEER_REPLY/);
  const [plan,site,summary]=b.runs[0].stages.map(x=>x.deliveries.at(-1));
  assert.equal(plan.edited,'CUSTOM_PLAN');
  assert.match(site.text,/验收通过/);
  assert.match(site.text,/第 1 项 · JSON 内容精确匹配/);
  assert.equal(site.decision,'accepted');
  assert.equal(summary.text,'DELIVERY_SUMMARY');
  assert.doesNotMatch(textContent(app.requests.at(-1)),/PRIVATE_ENGINEER_REPLY|report.json json-exact/);
  await act(web,{action:'review',run,step:'report',approve:true});
  assert.equal((await board(web)).runs[0].status,'completed');
});

test('team templates round trip without copying owner authority, resources, active jobs or personal messages',async t=>{
  const app=await fixture(t);
  await app.initProject();
  await app.cli('link','gallery');
  const web=await app.open();
  const team=(await board(web)).templates[0];
  team.roles[0].mentor='TEACHER';
  team.roles[0].knowledge=[{name:'private',text:'HIDDEN_TEXT'}];
  team.roles[0].tools=['read'];
  team.projects=['gallery'];
  team.flows[0].trigger={kind:'daily',at:'00:00'};
  team.flows.push({id:'site',name:'执行',goal:'PROJECT_SCOPE',
    steps:[{id:'deploy',name:'检查',role:'product',project:'gallery',checks:['file:README.md exists'],instruction:'现场核对'}]});
  const id=await act(web,{action:'save_team',team});
  const file=JSON.parse(await app.cli('team','export',id));
  assert.equal(file.team.flows.length,1);
  assert.equal(file.team.flows[0].trigger.kind,'manual');
  assert.deepEqual(file.team.projects,[]);
  assert.doesNotMatch(JSON.stringify(file),/HIDDEN_TEXT|gallery|PROJECT_SCOPE|TEACHER/);
  const preview=await web.post('work/template',{action:'preview',file});
  assert.equal(preview.status,200);
  const output=await preview.json();
  assert.notEqual(output.team.id,id);
  assert.equal((await board(web)).teams.length,1);
  await app.cli('team','import',JSON.stringify(file),'复制组');
  assert.equal((await board(web)).teams.length,2);
  const exported=await web.post('work/template',{action:'export',team:id,revision:(await board(web)).revision});
  assert.deepEqual((await exported.json()).file,file);
  file.team.roles[0].tools=['bash'];
  assert.equal((await web.post('work/template',{action:'preview',file})).status,409);
  assert.equal((await board(web)).runs.length,0);
  assert.equal(app.requests.length,0);
});

test('alternating the same member in two teams retains only four matching pairs',async t=>{
  let reply;
  const app=await fixture(t,()=>reply);
  const names=['NORTH','SOUTH'];
  for (const name of names) await app.cli('team','new','personal',name);
  let web=await app.open();
  const teams=(await board(web)).teams;
  assert.deepEqual(teams.map(t=>t.name),names);
  const sizes={NORTH:[],SOUTH:[]};
  for (const team of teams) {
    team.roles.find(r=>r.id==='plan').knowledge.push({name:'schedule',text:'NOTE_'+team.name});
    await act(web,{action:'save_team',team});
  }
  async function turn(team,round,first=1) {
    const name=team.name;
    const mark=n=>name+'_'+String(n).padStart(2,'0');
    const input='QUESTION_'+mark(round)+' '+('x'.repeat(256));
    reply='ANSWER_'+mark(round)+' '+Array.from({length:256},(_,i)=>String.fromCharCode(0x4e00+i)).join('');
    const before=app.requests.length;
    const id=await act(web,{action:'talk',team:team.id,role:'plan',input});
    await wait(web,b=>b.turns.find(t=>t.id===id)?.state==='done');
    assert.equal(app.requests.length,before+1);
    const req=app.requests.at(-1);
    assert.equal(req.tools?.length??0,0);
    const msg=JSON.stringify(req);
    const expected=['QUESTION_'+mark(round)];
    for (let n=Math.max(first,round-4);n<round;n++) {
      expected.push('QUESTION_'+mark(n),'ANSWER_'+mark(n));
    }
    const observed=new Set(msg.match(/(?:QUESTION|ANSWER)_(?:NORTH|SOUTH)_\d+/g));
    assert.deepEqual([...observed].sort(),expected.sort());
    assert.ok(msg.includes('NOTE_'+name));
    assert.ok(!msg.includes(name==='NORTH'?'SOUTH':'NORTH'));
    return app.bytesReceived.at(-1);
  }
  for (let i=1;i<=10;i++) {
    if (i===6) {
      await app.close();
      web=await app.open();
    }
    for (const team of teams) sizes[team.name].push(await turn(team,i));
  }
  t.diagnostic('Request bytes for each member per round '+JSON.stringify(sizes));
  for (const series of Object.values(sizes)) {
    const steady=series.slice(4);
    assert.ok(Math.max(...steady)-Math.min(...steady)<256);
  }
  teams[0].roles.find(r=>r.id==='plan').standard='只提交一份表格';
  await act(web,{action:'save_team',team:teams[0]});
  await turn(teams[0],11,11);
  await turn(teams[1],11);
  assert.equal((await board(web)).turns.length,22);
});
