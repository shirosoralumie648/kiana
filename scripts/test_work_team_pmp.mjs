// Exercise the real scheduler, HTTP owner endpoint, role prompts and CLI.
import assert from 'node:assert/strict';
import test from 'node:test';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {fixture,textContent} from './personal_desk_fixture.mjs';
import {board,act,wait} from './work_team_fixture.mjs';

// Check exactly what reached the streaming provider, including duplicate
// injection via a second prompt layer and accidental tool grants.
const assertSkills=(req,...expected)=>{
  const names=Array.from(textContent(req).matchAll(/\[pmp-([a-z-]+)\]/g),m=>m[1]);
  assert.deepEqual(names.sort(),expected.sort());
  assert.equal(req.tools?.length??0,0);
};
const pkg=(owner,output,check)=>({owner,output,check});
// Each planning step gets its own part of the nine skills. See docs/wiki/16-work-teams.md.
const forTeam=['task-shape','team-charter','work-packages','estimate-budget','risk-register'];
const forHandoff=['flow-control','change-control','stakeholder-comms','retro'];
const plan={name:'发布小组',goal:'给用户一份简明的更新说明',lead:'编辑',
  packages:[pkg('编辑','更新公告','逐项说明用户影响'),pkg('质量工程师','风险清单','有可复现的触发条件')]};
const proposed={reply:'分两项独立准备，由编辑汇总。',plan};
const advisory={reply:'请另外核实版本范围。',packages:[pkg('版本管理员','版本表','标明每项的版本')]};
const create={action:'staff',scope:{kind:'create'},input:'PMP_CREATE'};
const request=(team,step,input='PMP_SPLIT')=>({action:'staff',scope:{kind:'package',flow:'main',step},team,input});
const adopt=turn=>({action:'apply_proposal',turn});
const refine=(turn,input)=>({action:'refine_staff',turn,input});
const done=async(web,id,state='done')=>{
  const row=b=>b.turns.find(x=>x.id===id);
  return row(await wait(web,b=>row(b)?.state===state));
};
const reject=async(web,command)=>{
  const {revision}=await board(web);
  const res=await web.post('work',{revision,command});
  assert.equal(res.status,409);
  assert.equal((await board(web)).revision,revision);
};
const savedBoard=async app=>JSON.parse(await readFile(join(app.env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-pm','teams.json')));

test('a reviewed Sub-PM proposal can travel via stdin with no project grants, secrets in argv or launch',async t=>{
  const app=await fixture(t,()=>assert.fail('unexpected model turn'));
  function pipe(input,...extra) {
    const pending=promisify(execFile)(app.binary,['--offline','work','team','flat','--stdin',...extra],
      {cwd:app.cwd,env:app.env,timeout:15000});
    pending.child.stdin.end(input);
    return pending;
  }
  const reviewed={...plan,goal:"REVIEWED_ONLY 介绍 Kiana's Work 功能"};
  const body=JSON.stringify(reviewed,null,2)+'\n';
  const max=body+' '.repeat(65536-Buffer.byteLength(body));
  const invalid=['',body+body,max+' ',Buffer.concat([Buffer.from(body),Buffer.from([255])]),
    body.replace('{','{"name":"duplicate",'),JSON.stringify({...reviewed,projects:['gallery']})];
  for (const input of invalid) {
    await assert.rejects(pipe(input),error=>error.code===2 && !/REVIEWED_ONLY/.test(error.stderr+error.stdout+error.cmd));
  }
  await assert.rejects(pipe(body,'--lead','编辑'));
  assert.equal(JSON.parse(await app.cli('team','--json')).teams.length,0);
  const {stdout,stderr}=await pipe(max);
  assert.doesNotMatch(stdout+stderr,/REVIEWED_ONLY/);
  const state=JSON.parse(await app.cli('team','--json'));
  assert.equal(state.teams.length,1);
  assert.equal(state.teams[0].brief,reviewed.goal);
  assert.deepEqual(state.teams[0].projects,[]);
  assert.equal(state.turns.length+state.runs.length+app.requests.length,0);
});

test('PMP commands and manual teams are genuinely offline, reusable and on the legacy schema',async t=>{
  const app=await fixture(t,()=>assert.fail('unexpected model turn'));
  const list=await app.cli('team','skills');
  for (const name of [...forTeam,...forHandoff].map(x=>'pmp-'+x)) {
    assert.ok(list.includes(name));
    assert.ok((await app.cli('team','skills',name)).includes('name: '+name));
  }
  await assert.rejects(app.cli('team','skills','../not-a-skill'));
  await assert.rejects(app.cli('team','flat','组','目标','--member','甲','公告','写明影响','--lead','管理层'));
  await app.cli('team','flat','小事','安排周末','--member','小张','行程','列出交通');
  await app.cli('team','flat',JSON.stringify(plan));
  await app.cli('team','flat','并行','做攻略','--member','小林','交通','有车次',
    '--member','小吴','酒店','有价格','--lead','小吴');
  const data=JSON.parse(await app.cli('team','--json'));
  assert.equal(data.pmp.length,9);
  assert.deepEqual(data.teams.map(x=>x.flows[0].steps.length),[1,3,3]);
  assert.equal(data.teams[2].flows[0].steps.at(-1).role,data.teams[2].roles[1].id);
  assert.equal(data.teams[0].flows[0].steps[0].review,true);
  assert.equal((await savedBoard(app)).version,1);
  assert.equal(data.turns.length+data.runs.length+app.requests.length,0);
  assert.match(await app.cli('team','brief'),/没有未完成/);
  const portable=await app.cli('team','export',data.teams[1].id);
  await app.cli('team','import',portable,'复用发布组');
  const copy=JSON.parse(await app.cli('team','--json')).teams.at(-1);
  assert.deepEqual(copy.flows,data.teams[1].flows);
  assert.notEqual(copy.id,data.teams[1].id);
});

test('PM and Sub-PM produce reviewable flat proposals; live peer work joins and revises only one branch',async t=>{
  let active=0,max=0;
  const app=await fixture(t,async req=>{
    const msg=textContent(req);
    if (msg.includes('PMP_CREATE')) return JSON.stringify(proposed);
    if (msg.includes('PMP_SPLIT')) return JSON.stringify(advisory);
    if (msg.includes('ILLEGAL_REPORT')) return JSON.stringify(proposed);
    if (msg.includes('REPORT_HERE')) return JSON.stringify({reply:'等你验收编辑提交的合并交付。'});
    if (msg.includes('PM_STATUS') || msg.includes('<work-teams')) return '等待你验收';
    if (msg.includes('PARALLEL_TEST')) {
      ++active;max=Math.max(max,active);
      await delay(210);
      --active;
      if (msg.includes('ANNOUNCEMENT_OUT')) return 'MERGED_OUT';
      if (msg.includes('VERSION_OUT')) return 'ANNOUNCEMENT_OUT';
      return msg.includes('版本表')?'VERSION_OUT':'RISK_OUT';
    }
    return '回复';
  });
  let web=await app.open();
  const id=await act(web,create);
  const turn=await done(web,id);
  assertSkills(app.requests.at(-1),...forTeam);
  assert.equal((await savedBoard(app)).version,2);
  assert.equal(turn.proposal.roles.length,2);
  assert.ok(turn.staffingPreview.some(x=>x.includes('由 编辑 汇总')));
  assert.equal((await board(web)).teams.length,0);
  await reject(web,{...adopt(id),flow:'main'});
  const team=await act(web,adopt(id));
  await reject(web,adopt(id));
  const base=(await board(web)).teams[0];
  assert.equal(base.projects.length,0);
  const [main,risk,joiner]=base.flows[0].steps;
  assert.deepEqual(joiner.after,[main.id,risk.id]);
  await reject(web,request(team,joiner.id));
  const second=await act(web,request(team,main.id));
  const sub=await done(web,second);
  const msg2=textContent(app.requests.at(-1));
  assert.match(msg2,/Sub-PM/);
  assertSkills(app.requests.at(-1),...forTeam,...forHandoff);
  assert.match(msg2,/逐项说明用户影响/);
  assert.doesNotMatch(msg2,/PMP_CREATE|有可复现的触发条件/);
  assert.ok(sub.staffingPreview.join(' ').includes('版本表'));
  await reject(web,{...adopt(second),flow:'main'});
  assert.equal((await board(web)).teams[0].roles.length,2);
  await app.close();
  web=await app.open();
  assert.equal(await act(web,adopt(second)),team);
  const after=await board(web);
  assert.equal(after.runs.length,0);
  const f=after.teams[0].flows[0], peer=f.steps[0];
  await reject(web,request(team,peer.id));
  assert.deepEqual(f.steps[1],{...main,after:[peer.id]});
  assert.deepEqual(f.steps[2],risk);
  assert.deepEqual(f.steps[3],joiner);
  assert.ok(after.teams[0].roles.every(x=>!x.tools.length && !x.knowledge.length));
  const run=await act(web,{action:'start',team,flow:'main',goal:'PARALLEL_TEST'});
  const pending=await wait(web,b=>b.runs[0]?.stages.at(-1)?.phase==='review');
  assert.equal(pending.responsibilities.length,1);
  assert.equal(pending.responsibilities[0].owner,'编辑');
  assert.equal(pending.responsibilities[0].next,'等你验收');
  assert.equal(pending.runs[0].stages.at(-1).deliveries[0].text,'MERGED_OUT');
  assert.ok(max>=2);
  for (const req of app.requests.slice(2)) assertSkills(req);
  const join=textContent(app.requests.at(-1));
  assert.match(join,/RISK_OUT/);
  assert.match(join,/更新公告 · 逐项说明用户影响/);
  assert.match(join,/风险清单 · 有可复现的触发条件/);
  assert.doesNotMatch(join,/VERSION_OUT|标明每项的版本/);
  const editor=app.requests.slice(2).map(textContent).find(x=>x.includes('VERSION_OUT'));
  assert.match(editor,/版本表 · 标明每项的版本/);
  assert.doesNotMatch(editor,/有可复现的触发条件/);
  assert.deepEqual(pending.runs[0].inputChecks,{
    [main.id]:['版本表 · 标明每项的版本'],
    [joiner.id]:['更新公告 · 逐项说明用户影响','风险清单 · 有可复现的触发条件']
  });
  const brief=await app.cli('team','brief',run);
  assert.match(brief,/编辑 · 合并交付 · 等你验收/);
  assert.doesNotMatch(brief,/PARALLEL_TEST|MERGED_OUT/);
  const follow=brief.split('\n').map(line=>line.trim()).find(line=>line.startsWith('kiana work team brief '));
  assert.equal(follow,`kiana work team brief ${run} ${joiner.id}`);
  const local=await app.cli(...follow.split(' ').slice(2));
  assert.match(local,/更新公告/);
  assert.match(local,/风险清单/);
  assert.doesNotMatch(local,/版本表|RISK_OUT|PARALLEL_TEST|MERGED_OUT/);
  const report={action:'staff',team,scope:{kind:'checkpoint',run,step:joiner.id},input:'REPORT_HERE'};
  await reject(web,{...report,team:'wrong-team'});
  const failed=await done(web,await act(web,{...report,input:'ILLEGAL_REPORT'}),'failed');
  assert.equal(failed.proposal,null);
  const note=await done(web,await act(web,report));
  assert.match(note.answer,/等你验收/);
  await reject(web,adopt(note.id));
  await reject(web,refine(note.id,'不能从简报派工'));
  const req=app.requests.at(-1);
  assertSkills(req,...forHandoff);
  assert.doesNotMatch(textContent(req),/版本表|RISK_OUT|PARALLEL_TEST|MERGED_OUT|上报原文|ILLEGAL_REPORT|逐项说明用户影响/);
  await done(web,await act(web,{action:'talk',team,role:'pm',input:'PM_STATUS'}));
  assertSkills(app.requests.at(-1),'team-charter','flow-control');
  assert.match(textContent(app.requests.at(-1)),/等你验收/);
  const question=await web.post('turn',{revision:(await web.read()).revision,text:'团队分工 发布小组'});
  assert.ok(question.ok);
  await web.idle();
  const attachment=textContent(app.requests.at(-1));
  assert.match(attachment,/pmp-flow-control/);
  assert.match(attachment,/等你验收/);
  assert.doesNotMatch(attachment,/PARALLEL_TEST|MERGED_OUT|PMP_SPLIT/);
  await act(web,{action:'review',run,step:joiner.id,approve:false,target:main.id,feedback:'补充影响'});
  const revised=await wait(web,b=>b.runs[0].stages.at(-1).phase==='review');
  assert.deepEqual(revised.runs[0].stages.map(x=>x.attempt),[1,2,1,2]);
  assert.equal(revised.turns.find(t=>t.id===note.id).reportOutdated,true);
  await act(web,{action:'review',run,step:joiner.id,approve:true});
  assert.equal((await board(web)).responsibilities.length,0);
  assert.equal((await board(web)).runs[0].status,'completed');
  await act(web,{action:'delete_run',run});
  assert.ok((await board(web)).turns.every(t=>t.planning?.kind!=='checkpoint'));
});

test('a package planner has no ambient context; invalid, obsolete and cancelled plans do not escape',async t=>{
  let release;
  const gate=new Promise(resolve=>{release=resolve;});
  t.after(()=>release());
  const app=await fixture(t,async req=>{
    const msg=textContent(req);
    if (msg.includes('OLD_PACKAGE')) await gate;
    if (msg.includes('WRONG_FORM')) return JSON.stringify(proposed);
    if (msg.includes('BAD_PRIVILEGE')) {
      return JSON.stringify({reply:'修改',packages:[{...advisory.packages[0],project:'secret'}]});
    }
    if (msg.includes('STAY_SOLO')) return JSON.stringify({reply:'一人足够。'});
    if (msg.includes('Staff only this existing Work package')) {
      return JSON.stringify({reply:'复用专业成员。',packages:[pkg('技术负责人','风险复核','列出影响')]});
    }
    return 'DM_REPLY';
  });
  await app.cli('team','new','product');
  const web=await app.open();
  const original=(await board(web)).teams[0],team=original.id;
  const person=original.roles.find(x=>x.name==='技术负责人');
  person.knowledge=[{name:'资料',text:'KNOWLEDGE_SENTINEL'}];person.tools=['bash'];
  const flow=structuredClone(original.flows[0]);
  flow.id='other';flow.name='OTHER_FLOW';
  flow.steps[0].instruction='OTHER_INSTRUCTION';
  original.flows.push(flow);
  await act(web,{action:'save_team',team:original});
  await done(web,await act(web,{action:'talk',role:person.id,team,input:'MEMBER_DM'}));
  assertSkills(app.requests.at(-1));
  const turn=async(input,state)=>done(web,await act(web,request(team,'scope',input)),state);
  for (const text of ['WRONG_FORM','BAD_PRIVILEGE']) {
    const invalid=await turn(text,'failed');
    assert.ok(!invalid.proposal);
    await reject(web,adopt(invalid.id));
  }
  const single=await turn('STAY_SOLO');
  assert.equal(single.proposal,null);
  const reuse=await turn('PMP_REUSE');
  const info=textContent(app.requests.at(-1));
  assert.match(info,/技术负责人/);
  assert.doesNotMatch(info,/WRONG_FORM|STAY_SOLO|BAD_PRIVILEGE|KNOWLEDGE_SENTINEL|OTHER_FLOW|OTHER_INSTRUCTION|MEMBER_DM|DM_REPLY|bash/);
  assert.equal(app.requests.at(-1).tools?.length??0,0);
  assert.match(reuse.staffingPreview.join(' '),/复用，执行时带入 1 份资料/);
  assert.deepEqual(reuse.proposal.roles,original.roles);
  const extra=await done(web,await act(web,refine(reuse.id,'PMP_REVISE')));
  const revised=textContent(app.requests.at(-1));
  assert.equal(extra.refines,reuse.id);
  assert.deepEqual(extra.planning,reuse.planning);
  assert.match(revised,/PMP_REVISE/);
  assert.match(revised,/PMP_REUSE/);
  assert.match(revised,/风险复核/);
  assert.match(revised,/列出影响/);
  assert.doesNotMatch(revised,/WRONG_FORM|STAY_SOLO|KNOWLEDGE_SENTINEL|OTHER_FLOW|OTHER_INSTRUCTION|MEMBER_DM|DM_REPLY|bash/);
  const stale=await act(web,request(team,'scope','OLD_PACKAGE'));
  await wait(web,b=>b.turns.at(-1).state==='working');
  original.brief='范围变更';
  await act(web,{action:'save_team',team:original});
  release();
  assert.match((await done(web,stale,'failed')).answer,/变化/);
  await reject(web,adopt(reuse.id));
  await reject(web,refine(extra.id,'AFTER_CHANGE'));
  const pending=await act(web,request(team,'scope','SLOW_TURN'));
  await wait(web,b=>b.turns.at(-1).state==='working');
  await act(web,{action:'cancel_turn',turn:pending});
  await done(web,pending,'cancelled');
  await reject(web,adopt(pending));
  const final=await board(web);
  assert.deepEqual(final.teams,[original]);
  assert.equal(final.runs.length,0);
  assert.ok(final.turns.every(x=>!x.proposal));
});


test('revisions carry only a selected planning chain and invalidate on deletion, adoption or a stale scope',async t=>{
  let release;
  const gate=new Promise(resolve=>{release=resolve;});
  t.after(()=>release());
  const app=await fixture(t,async req=>{
    const msg=textContent(req);
    if (msg.includes('WAIT_FOR_DELETION')) await gate;
    if (msg.includes('CHANGE_LEAD')) return JSON.stringify({...proposed,plan:{...plan,lead:'质量工程师'}});
    if (msg.includes('WITH_RISKS')) return JSON.stringify(proposed);
    return JSON.stringify({reply:'需要兼容性风险清单吗？'});
  });
  let web=await app.open();
  const original=await done(web,await act(web,{...create,input:'ANNOUNCEMENT_ONLY'}));
  assert.equal(original.proposal,null);
  const unrelated=await done(web,await act(web,{...create,input:'DIFFERENT_SECRET'}));
  assert.doesNotMatch(textContent(app.requests.at(-1)),/ANNOUNCEMENT_ONLY/);
  const complete=await done(web,await act(web,refine(original.id,'WITH_RISKS')));
  let msg=textContent(app.requests.at(-1));
  assert.match(msg,/ANNOUNCEMENT_ONLY/);
  assert.match(msg,/需要兼容性风险清单吗/);
  assert.doesNotMatch(msg,/DIFFERENT_SECRET/);
  assert.equal(complete.refines,original.id);
  assert.equal(complete.proposal.roles.length,2);
  await app.close();
  web=await app.open();
  const updated=await done(web,await act(web,refine(complete.id,'CHANGE_LEAD')));
  msg=textContent(app.requests.at(-1));
  for (const part of ['ANNOUNCEMENT_ONLY','WITH_RISKS','逐项说明用户影响','有可复现的触发条件']) {
    assert.ok(msg.includes(part),part);
  }
  assert.doesNotMatch(msg,/DIFFERENT_SECRET/);
  assert.ok(updated.staffingPreview.at(-1).includes('由 质量工程师 汇总'));
  const inFlight=await act(web,refine(unrelated.id,'WAIT_FOR_DELETION'));
  await wait(web,b=>b.turns.at(-1).state==='working');
  await act(web,{action:'delete_turn',turn:unrelated.id});
  release();
  await done(web,inFlight,'failed');
  await reject(web,refine(inFlight,'IGNORE_FAILURE'));
  await reject(web,adopt(inFlight));
  await act(web,adopt(updated.id));
  await reject(web,refine(original.id,'STALE'));
  const final=await board(web);
  assert.equal(final.teams.length,1);
  assert.equal(final.runs.length,0);
});

test('a split root and its same-input peer receive the approved reference; downstream sees only direct outputs',async t=>{
  const app=await fixture(t,req=>{
    const msg=textContent(req);
    if (msg.includes('PMP_SPLIT')) return JSON.stringify(advisory);
    if (msg.includes('PRIVATE_INITIAL_TOPIC')) return 'UNEDITED_SOURCE';
    if (msg.includes('MAIN_RESULT')) return 'COMBINED';
    if (msg.includes('VERIFIED_INPUT')) return 'MAIN_RESULT';
    if (msg.includes('版本表')) return 'VERIFIED_INPUT';
    return 'RISK_INPUT';
  });
  await app.cli('team','flat',JSON.stringify(plan));
  const web=await app.open();
  const base=(await board(web)).teams[0], team=base.id;
  const id=await act(web,request(team,base.flows[0].steps[0].id));
  await done(web,id);
  await act(web,adopt(id));
  const run=await act(web,{action:'assign',team,role:base.roles[0].id,goal:'PRIVATE_INITIAL_TOPIC',review:true});
  await wait(web,b=>b.runs[0].status==='waiting');
  await act(web,{action:'review',run,step:'task',approve:true,edited:'EXPLICIT_REFERENCE'});
  const n=app.requests.length;
  await act(web,{action:'follow_up',run,step:'task',attempt:1,flow:'main',goal:'CHECK_SOURCES'});
  const next=await wait(web,b=>b.runs[1].status==='waiting');
  assert.equal(next.runs[1].stages.at(-1).deliveries[0].text,'COMBINED');
  const calls=app.requests.slice(n).map(textContent);
  assert.equal(calls.length,4);
  for(const msg of calls) assert.doesNotMatch(msg,/UNEDITED_SOURCE|PRIVATE_INITIAL_TOPIC/);
  for(const msg of calls.slice(0,3)) assert.match(msg,/EXPLICIT_REFERENCE/);
  assert.doesNotMatch(calls.at(-1),/EXPLICIT_REFERENCE|VERIFIED_INPUT/);
  assert.match(calls.at(-1),/RISK_INPUT/);
});


test('Sub-PM can supplement a reviewed plan before a real project handoff without changing site grants or checks',async t=>{
  const app=await fixture(t,req=>{
    const msg=textContent(req);
    const tools=req.tools?.map(x=>x.function.name)??[];
    if (tools.includes('write')) {
      return req.messages.some(m=>m.role==='tool')?'SITE_INTERNAL':
        {name:'write',args:{path:'release.json',content:'{"allowed":true}'}};
    }
    if (msg.includes('Staff only this existing Work package')) {
      return JSON.stringify({reply:'只在方案阶段补充。',packages:[
        pkg('用户研究','影响说明','按场景列影响'),pkg('运维顾问','回退步骤','涵盖触发条件')]});
    }
    if (msg.includes('Fulfill only this step')) {
      if (msg.includes('验收通过')) return 'DELIVERY_CHECKED';
      if (msg.includes('DRAFT_RISK') && msg.includes('DRAFT_ROLLBACK')) return 'UNAPPROVED_PLAN';
      return msg.includes('按场景列影响')?'DRAFT_RISK':'DRAFT_ROLLBACK';
    }
    return JSON.stringify({action:'dispatch',steps:['执行批准的文件交付']});
  });
  await app.initProject();
  await app.cli('link','gallery');
  await app.cli('team','delivery','gallery','交付发布配置','--write','--name','发布组',
    '--accept','file:release.json json-exact:{"allowed":true}');
  const web=await app.open();
  const initial=await board(web);
  const original=initial.teams[0],team=original.id;
  const [plan,site,final]=original.flows[0].steps;
  assert.deepEqual(initial.staffable,[{team,flow:'main',steps:[plan.id]}]);
  await reject(web,request(team,site.id));
  await reject(web,request(team,final.id));
  const suggestion=await done(web,await act(web,request(team,plan.id)));
  const spec=textContent(app.requests.at(-1));
  assert.match(spec,/beforeProjectHandoff/);
  assert.doesNotMatch(spec,/gallery|release\.json|json-exact|研发工程师|bash/);
  assert.match(suggestion.staffingPreview.at(-1),/确认方案后才能派工/);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  await act(web,adopt(suggestion.id));
  const prepared=(await board(web)).teams[0];
  assert.deepEqual(prepared.projects,original.projects);
  assert.deepEqual(prepared.roles.slice(0,3),original.roles);
  assert.deepEqual(prepared.flows[0].steps.slice(3),[site,final]);
  assert.ok(prepared.roles.slice(3).every(r=>!r.tools.length));
  const run=await act(web,{action:'start',team,flow:'main'});
  const get=(b,id)=>b.runs[0]?.stages.find(s=>s.id===id);
  const pending=await wait(web,b=>get(b,plan.id)?.phase==='review');
  assert.equal(get(pending,plan.id).deliveries[0].text,'UNAPPROVED_PLAN');
  assert.equal(get(pending,site.id).phase,'queued');
  assert.equal((await web.read()).portfolio.tickets.length,0);
  assert.deepEqual(pending.runs[0].inputChecks.plan,['影响说明 · 按场景列影响','回退步骤 · 涵盖触发条件']);
  assert.ok(app.requests.every(r=>!r.tools?.length));
  await act(web,{action:'review',run,step:plan.id,approve:true,edited:'APPROVED_ONLY'});
  const queued=await wait(web,b=>get(b,site.id)?.problem==='待项目接单');
  const ticket=get(queued,site.id).ticket;
  assert.equal((await web.read()).portfolio.tickets.length,1);
  await app.cli('take',ticket,'--permission-mode','default','--allow','Write(./release.json)');
  const result=await wait(web,b=>get(b,final.id)?.phase==='review');
  assert.deepEqual(JSON.parse(await readFile(join(app.cwd,'release.json'),'utf8')),{allowed:true});
  assert.equal(get(result,site.id).deliveries[0].decision,'accepted');
  const atSite=app.requests.filter(r=>r.tools?.some(x=>x.function.name==='write'));
  assert.ok(atSite.length>0);
  for (const req of atSite) {
    assert.match(textContent(req),/APPROVED_ONLY/);
    assert.doesNotMatch(textContent(req),/DRAFT_RISK|DRAFT_ROLLBACK|UNAPPROVED_PLAN/);
    assert.ok(!req.tools.some(t=>t.function.name==='bash'));
  }
  assert.equal(get(result,final.id).deliveries[0].text,'DELIVERY_CHECKED');
  assert.doesNotMatch(textContent(app.requests.at(-1)),/DRAFT_RISK|DRAFT_ROLLBACK|SITE_INTERNAL/);
  await act(web,{action:'review',run,step:final.id,approve:true});
  assert.equal((await board(web)).runs[0].status,'completed');
});

test('six contributors respect the four-job limit, pause the queue and send all checks to one lead',async t=>{
  const parts=Array.from({length:6},(_,i)=>pkg('成员'+i,'材料'+i,'CHECK_'+i));
  const spec={name:'并行对照',goal:'核对六份独立材料',lead:'成员5',packages:parts};
  let release;
  const held=new Promise(resolve=>{release=resolve;});
  const app=await fixture(t,async req=>{
    const msg=textContent(req);
    if (msg.includes('RESULT_')) return 'COMBINED';
    const i=parts.findIndex(item=>msg.includes(item.check));
    await held;
    return 'RESULT_'+i;
  });
  await assert.rejects(app.cli('team','flat',JSON.stringify({...spec,packages:[...parts,pkg('第七人','附录','核对来源')]})));
  await app.cli('team','flat',JSON.stringify(spec));
  const web=await app.open();
  const team=(await board(web)).teams[0];
  const flow=team.flows[0], join=flow.steps.at(-1);
  assert.equal(join.role,team.roles[5].id);
  const run=await act(web,{action:'start',team:team.id,flow:flow.id,goal:spec.goal});
  try {
    const busy=await wait(web,()=>app.requests.length>=4);
    assert.equal(busy.runs[0].stages.filter(x=>x.phase==='working').length,4);
    assert.equal(busy.runs[0].stages.filter(x=>x.phase==='queued').length,3);
    await act(web,{action:'pause',run,paused:true});
  } finally {
    release();
  }
  const paused=await wait(web,b=>b.runs[0].stages.filter(x=>x.phase==='done').length===4);
  assert.equal(app.requests.length,4);
  assert.equal(paused.responsibilities.filter(row=>row.next==='等待恢复').length,2);
  assert.equal(paused.responsibilities.find(row=>row.step===join.id).waitingOn.length,2);
  await act(web,{action:'pause',run,paused:false});
  const ready=await wait(web,b=>b.runs[0].stages.at(-1).phase==='review');
  assert.equal(app.requests.length,7);
  const handoff=textContent(app.requests.at(-1));
  for (const [i,p] of parts.entries()) {
    assert.ok(handoff.includes(p.output+' · '+p.check) && handoff.includes('RESULT_'+i));
    assert.equal(ready.runs[0].stages[i].attempt,1);
  }
  assert.equal(ready.responsibilities.length,1);
  assert.equal(ready.responsibilities[0].owner,spec.lead);
  await act(web,{action:'review',run,step:join.id,approve:true});
  assert.equal((await board(web)).runs[0].status,'completed');
});
