// Real, local Work host + Chromium. Run with KIANA_PLAYWRIGHT=.../playwright/index.mjs.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import test from 'node:test';
import {pathToFileURL} from 'node:url';
import {fixture,textContent} from './personal_desk_fixture.mjs';

const playwright=process.env.KIANA_PLAYWRIGHT;
const options={timeout:120000,skip:!playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs'};
const screens=process.env.KIANA_DESK_SCREENSHOTS;
const click=(root,name)=>root.getByRole('button',{name,exact:true}).click();
const dialog=page=>page.locator('#work-dialog');
const view=page=>page.locator('#work-view');
const rail=page=>page.locator('#work-sidebar');
const fill=(root,name,value)=>root.getByLabel(name,{exact:false}).first().fill(value);

// Exercise a real in-flight save without depending on the speed of loopback.
async function holdWork(page,web,method) {
  let release;
  const held=new Promise(resolve=>{release=resolve;});
  await page.route(web.origin+'/api/work',async route=>{
    if (route.request().method()===method) await held;
    return route.continue();
  });
  return release;
}

async function capture(page,name) {
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'outer viewport too wide');
  if (screens) {
    await page.evaluate(()=>document.fonts.ready);
    await page.screenshot({path:join(screens,name+'.png')});
  }
}

async function launch(t,app) {
  const {chromium}=await import(pathToFileURL(playwright));
  const web=await app.open();
  const browser=await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const errors=[];
  const open=async(width=1440,height=920,invitation)=>{
    const phone=width<740;
    const page=await browser.newPage({viewport:{width,height},isMobile:phone,hasTouch:phone,locale:'zh-CN'});
    page.setDefaultTimeout(12000);
    page.on('pageerror',e=>errors.push(e.message));
    page.on('console',m=>{if (m.type()==='error' && /Content Security Policy/.test(m.text())) errors.push(m.text());});
    await page.route('**/*',route=>{
      if (new URL(route.request().url()).origin===web.origin) return route.continue();
      errors.push('Unexpected network request');return route.abort();
    });
    if (invitation) {
      await page.goto(invitation);
      await page.locator('#submit').waitFor({state:'visible'});
      assert.ok(!(await page.evaluate(()=>location.hash)));
      return page;
    }
    await page.goto(web.url);
    await page.waitForSelector('#connection.ready');
    await page.locator('#work-sidebar .team-switch').waitFor({state:'attached'});
    return page;
  };
  return {open,web,errors};
}

test('team setup, parallel workflow, owner review, desktop and phone share artifacts',options,async t=>{
  const app=await fixture(t,request=>{
    const body=textContent(request);
    if (body.includes('汇总为按时间排序的清单')) return '周末计划初稿 <img src="bad">。';
    return '按预算安排两项室内活动，开放时间待确认。';
  });
  const {open,errors}=await launch(t,app);
  const page=await open();
  await capture(page,'work-home');
  await page.locator('.empty-team .primary').click();
  await capture(page,'work-templates');
  await dialog(page).locator('.template').filter({hasText:'生活助理组'}).click();
  await click(dialog(page),'确认创建');
  await view(page).getByText('活动安排',{exact:true}).waitFor();
  await capture(page,'work-flows');
  await click(view(page),'编辑流程');
  await capture(page,'work-editor');
  await click(dialog(page),'取消');
  await click(view(page),'运行流程');
  await fill(dialog(page),'本次目标','规划周末的室内活动，两人预算 300 元。');
  await click(dialog(page),'确认运行');
  await view(page).getByRole('button',{name:'确认通过'}).waitFor();
  assert.equal(await view(page).locator('img').count(),0);
  await capture(page,'work-run');
  await click(rail(page),'任务总览');
  await capture(page,'work-tasks');
  await click(view(page),'列表');
  await view(page).getByPlaceholder('搜索任务').fill('周末');
  await view(page).locator('.list-row').first().click();
  const phone=await open(390,844);
  await phone.locator('#tasks-tab').click();
  await capture(phone,'work-phone-tasks');
  await view(phone).locator('.task-card').first().click();
  await capture(phone,'work-phone-run');
  assert.ok(await view(phone).locator('.flow-map').evaluate(el=>el.scrollWidth===el.clientWidth));
  await click(view(phone),'编辑后通过');
  await fill(dialog(phone),'确认稿','周六 10 点美术馆见，记得带票。');
  await click(dialog(phone),'保存并通过');
  await view(phone).getByText('已完成',{exact:true}).waitFor();
  await page.locator('#refresh').click();
  await view(page).getByText('已完成',{exact:true}).waitFor();
  await click(rail(page),'产物空间');
  await capture(page,'work-files');
  await view(page).locator('.file-card').filter({hasText:'美术馆'}).click();
  assert.match(await dialog(page).innerText(),/周末计划初稿/);
  const saved=page.waitForEvent('download');
  await click(dialog(page),'下载 Markdown');
  assert.equal(await readFile(await (await saved).path(),'utf8'),'周六 10 点美术馆见，记得带票。');
  await click(dialog(page),'用产物继续');
  await fill(dialog(page),'后续目标','把日程写成一条短信');
  await click(dialog(page),'创建后续任务');
  await view(page).getByRole('button',{name:'确认通过'}).waitFor();
  await click(view(page),'查看引用');
  assert.match(await dialog(page).innerText(),/美术馆/);
  assert.doesNotMatch(await dialog(page).innerText(),/周末计划初稿/);
  await page.keyboard.press('Escape');
  await click(rail(page),'与行程规划师对话');
  await view(page).locator('#member-input').fill('请罗列这份清单还缺哪些时间信息');
  await click(view(page),'发送消息');
  await view(page).locator('.response.done').waitFor();
  await capture(page,'work-member');
  await page.locator('#lock').click();
  assert.doesNotMatch(await page.locator('body').textContent(),/美术馆|行程规划师|预算 300/);
  assert.deepEqual(errors,[]);
});

test('owner and visitor screens cover a reviewed lesson and one disclosed output',options,async t=>{
  const app=await fixture(t,()=> '原始交付不应直接共享');
  await app.cli('team','new','personal');
  const {open,errors}=await launch(t,app);
  const page=await open();
  await click(rail(page),'团队管理');
  const invite=async label=>{
    await click(view(page),'协作邀请');
    const d=dialog(page);
    await fill(d,'受邀人称呼',label);
    if (label==='同事') await d.locator('select[aria-label="协作权限"]').selectOption('flow');
    await click(d,'生成本机邀请');
    const url=await d.locator('.grant-link').inputValue();
    await d.locator('.wd-foot').getByRole('button',{name:'关闭'}).click();
    return open(390,844,url);
  };
  const mentor=await invite('李老师');
  await mentor.locator('#standard').fill('逐项说明用户需要准备的材料。');
  await mentor.locator('#name').fill('清单规范');
  await mentor.locator('#text').fill('每项分别列出截止时间。');
  await capture(mentor,'work-invite');
  await click(mentor,'提交带教建议');
  await mentor.getByText('已提交建议',{exact:true}).waitFor();
  await page.locator('#refresh').click();
  await click(view(page),'核对带教人建议');
  await capture(page,'work-lesson');
  await click(dialog(page),'采用建议');
  await view(page).locator('.grant-card').waitFor({state:'detached'});
  await click(rail(page),'与行程规划师对话');
  await view(page).getByText('带教人 · 李老师').waitFor();
  await click(rail(page),'团队管理');
  const viewer=await invite('同事');
  await viewer.locator('#goal').fill('周末去苏州看展');
  await click(viewer,'发起任务');
  await viewer.getByText('待工作台主人处理').waitFor();
  assert.doesNotMatch(await viewer.locator('body').textContent(),/原始交付|清单规范|截止时间/);
  await page.locator('#refresh').click();
  await click(view(page),'周末去苏州看展');
  await click(view(page),'编辑后通过');
  await fill(dialog(page),'确认稿','周六九点集合。');
  await click(dialog(page),'保存并通过');
  await view(page).getByText('已完成',{exact:true}).waitFor();
  await click(viewer,'刷新');
  await viewer.getByText('等待工作台主人分享交付。').waitFor();
  await click(rail(page),'团队管理');
  await click(view(page),'分享交付');
  assert.match(await dialog(page).innerText(),/周六九点集合/);
  await click(dialog(page),'确认分享');
  await click(viewer,'刷新');
  await viewer.getByText('周六九点集合。').waitFor();
  assert.doesNotMatch(await viewer.locator('body').textContent(),/原始交付|清单规范|截止时间/);
  await capture(viewer,'work-shared');
  await click(view(page),'撤销邀请');
  await click(dialog(page),'撤销邀请');
  await click(viewer,'刷新');
  await viewer.getByText('邀请已结束或失效').waitFor();
  assert.doesNotMatch(await viewer.locator('body').textContent(),/九点集合/);
  assert.deepEqual(errors,[]);
});

test('conversational team building, targeted teaching, routing and the native flow editor',options,async t=>{
  const proposal={id:'demo',name:'市场研究室',brief:'研究用户反馈',roles:[
    {id:'insights',name:'研究员',duty:'梳理素材',standard:'列出未知项'},
    {id:'ops',name:'运营助理',duty:'核对原文',standard:'检查原始描述'}],
    flows:[{id:'study',name:'需求调研',goal:'归纳需求',steps:[
      {id:'main',name:'提炼',role:'insights',instruction:'提取主题',review:true}]}]};
  const app=await fixture(t,req=>{
    const msg=textContent(req);
    if (msg.includes('PLEASE_DESIGN')) return JSON.stringify({reply:'先从两个角色开始。',proposal});
    if (msg.includes('LESSON')) return JSON.stringify({reply:'增加引用要求。',duty:'整理和引用素材',standard:'列出来源及未知项'});
    if (msg.includes('DELEGATE')) return JSON.stringify({reply:'建议由研究员处理。',suggestion:{role:'insights',goal:'分析反馈'}});
    return '调研交付稿';
  });
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  const home=async text=>{
    await page.locator('#composer textarea').fill(text);
    await page.locator('#send').click();
  };
  await home('@未知成员 私人消息');
  assert.equal(await page.locator('#composer textarea').inputValue(),'@未知成员 私人消息');
  assert.equal(app.requests.length,0);
  await home('帮我组建市场团队 PLEASE_DESIGN');
  await click(view(page),'核对方案');
  await capture(page,'work-designer');
  await click(dialog(page),'采用方案');
  await view(page).getByText('需求调研',{exact:true}).waitFor();
  await click(rail(page),'与研究员对话');
  await click(view(page),'对话带教');
  await view(page).locator('#member-input').fill('LESSON 请记得注明来源');
  await click(view(page),'发送消息');
  await click(view(page),'核对带教建议');
  assert.match(await dialog(page).innerText(),/列出来源及未知项/);
  const release=await holdWork(page,web,'GET');
  try {
    await click(dialog(page),'采用带教建议');
    await dialog(page).waitFor({state:'hidden'});
    await click(rail(page),'Agent Flow');
    assert.equal(await view(page).getAttribute('data-page'),'flows');
  } finally {
    release();
  }
  await page.locator('#work-dialog[aria-busy]').waitFor({state:'detached'});
  assert.equal(await view(page).getAttribute('data-page'),'flows');
  assert.equal((await (await web.query('/api/work')).json()).teams[0].roles[0].standard,'列出来源及未知项');
  await click(view(page),'新建流程');
  const d=dialog(page);
  await fill(d,'流程名称','分析后复核');
  await fill(d,'默认目标','分析访谈内容');
  await fill(d,'步骤名称','分析内容');
  await fill(d,'交付要求','提取核心问题');
  await click(d,'添加步骤');
  await fill(d,'步骤名称','对照来源');
  await fill(d,'交付要求','检查引用是否准确');
  await d.locator('select[aria-label="执行成员"]').selectOption('ops');
  await d.getByLabel('等待我确认后继续').check();
  assert.ok(await d.getByLabel('1 · 分析内容').isChecked());
  await d.locator('.step-link').first().click();
  assert.ok(await d.getByLabel('2 · 对照来源').isDisabled());
  await click(d,'保存流程');
  await view(page).getByText('分析后复核',{exact:true}).waitFor();
  const snapshot=await (await web.query('/api/work')).json();
  const f=snapshot.teams[0].flows[1];
  assert.deepEqual(f.steps[1].after,[f.steps[0].id]);
  assert.equal(f.steps[1].role,'ops');
  assert.equal(f.steps[1].review,true);
  await click(rail(page),'私人管家');
  await home('请团队分析反馈 DELEGATE');
  await click(view(page),'核对并委派');
  assert.equal(await d.locator('select[aria-label="负责人"]').inputValue(),'insights');
  await click(d,'确认委派');
  await view(page).getByText('调研交付稿',{exact:true}).waitFor();
  assert.deepEqual((await web.read()).messages,[]);
  assert.deepEqual(errors,[]);
});


test('project delivery setup and reusable templates require explicit choices',options,async t=>{
  const app=await fixture(t);
  await app.initProject();
  await app.cli('link','gallery');
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  await click(rail(page),'团队管理');
  await click(view(page),'项目交付');
  const d=dialog(page);
  await fill(d,'团队名称','相册交付组');
  await fill(d,'默认交付目标','核实仓库根目录存在 README.md');
  await fill(d,'项目验收条件','file:README.md exists');
  await capture(page,'work-project-setup');
  await d.getByLabel('允许申请编辑与写入').check();
  await click(d,'创建交付流程');
  await view(page).locator('h3').getByText('项目交付',{exact:true}).waitFor();
  const b=await (await web.query('/api/work')).json();
  const site=b.teams[0].flows[0].steps[1];
  assert.equal(site.project,'gallery');
  assert.deepEqual(site.checks,['file:README.md exists']);
  assert.equal(b.runs.length,0);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  await click(view(page),'运行流程');
  assert.match(await d.innerText(),/file:README.md exists/);
  await click(d,'取消');
  await click(rail(page),'团队管理');
  await click(view(page),'导出模板');
  const saving=page.waitForEvent('download');
  await click(d,'下载模板');
  const saved=await saving;
  const body=await readFile(await saved.path());
  const data=JSON.parse(body);
  assert.deepEqual(data.team.flows,[]);
  assert.deepEqual(data.team.roles[1].tools,[]);
  await click(view(page),'导入模板');
  await d.locator('input[type=file]').setInputFiles({name:'review.json',mimeType:'application/json',buffer:body});
  await click(d,'检查模板');
  await d.getByText('模板只包含成员，创建后可添加流程。').waitFor();
  await click(d,'确认创建');
  await view(page).getByText('从一个具体目标开始').waitFor();
  assert.equal((await (await web.query('/api/work')).json()).teams.length,2);
  assert.deepEqual(errors,[]);
  assert.equal(app.requests.length,0);
});


test('a qualified mention changes one client, preserves its draft and opens artifacts in the task team',options,async t=>{
  const app=await fixture(t,req=>textContent(req).includes('TRAVEL_ASK')?'出行回复':'原团队交付');
  await app.cli('team','new','product','研发 小组');
  await app.cli('team','new','personal','出行 助理组');
  const team=JSON.parse(await app.cli('team','--json')).teams[0];
  await app.cli('team','run',team.id,team.flows[0].id,'研发评审');
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  const other=await open();
  await click(rail(page),'任务总览');
  await view(page).locator('.task-card').filter({hasText:'研发评审'}).click();
  await view(page).getByRole('button',{name:'确认通过'}).waitFor({timeout:30000});
  await click(rail(page),'私人管家');
  const draft=page.locator('#composer textarea');
  await draft.fill('@出行 助理组/未知成员 SECRET');
  await page.locator('#send').click();
  assert.match(await draft.inputValue(),/SECRET/);
  await draft.fill('TRAVEL_ASK');
  await page.locator('#mention').click();
  await dialog(page).getByLabel('选择团队').selectOption({label:'出行 助理组'});
  await dialog(page).locator('.member-card').filter({hasText:'预算助理'}).click();
  assert.equal(await draft.inputValue(),'@出行 助理组/预算助理 TRAVEL_ASK');
  await page.locator('#send').click();
  await view(page).getByText('出行回复',{exact:true}).waitFor();
  assert.match(await rail(page).locator('.team-switch').innerText(),/出行 助理组/);
  assert.match(await rail(other).locator('.team-switch').innerText(),/研发 小组/);
  await page.locator('#member-input').fill('TRAVEL_DRAFT');
  await click(rail(page),'任务总览');
  await view(page).locator('.task-card').filter({hasText:'研发评审'}).click();
  await click(rail(page),'产物空间');
  await view(page).locator('.file-card').filter({hasText:'原团队交付'}).first().waitFor();
  await click(rail(page),'私人管家');
  await draft.fill('@出行 助理组/预算助理 TRAVEL_ASK_2');
  await page.locator('#send').click();
  await view(page).getByText('出行回复',{exact:true}).nth(1).waitFor();
  assert.equal(await page.locator('#member-input').inputValue(),'TRAVEL_DRAFT');
  const board=await (await web.query('/api/work')).json();
  assert.deepEqual(board.turns.map(x=>x.role),['budget','budget']);
  assert.equal((await web.read()).messages.length,0);
  assert.doesNotMatch(JSON.stringify(app.requests),/SECRET|TRAVEL_DRAFT/);
  assert.doesNotMatch(textContent(app.requests.at(-1)),/研发评审|原团队交付/);
  assert.deepEqual(errors,[]);
});

test('an outdated launch or review keeps the local draft without overwriting another client',options,async t=>{
  const app=await fixture(t,()=> '初稿已整理');
  await app.cli('team','new','personal');
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  const d=dialog(page);
  const snapshot=async()=>(await web.query('/api/work')).json();
  await click(rail(page),'Agent Flow');
  await click(view(page),'运行流程');
  await fill(d,'本次目标','电脑上未确认的委派');
  const before=await snapshot();
  const team=before.teams[0];
  team.name='周末出行组';
  team.roles[0].duty='只安排上午的活动';
  const change=await web.post('work',{revision:before.revision,command:{action:'save_team',team}});
  assert.equal(change.status,200);
  await rail(page).locator('.team-switch').filter({hasText:team.name}).waitFor({state:'attached'});
  await click(d,'确认运行');
  await d.getByText(/团队配置已更新/).waitFor();
  assert.equal(await d.getByLabel('本次目标',{exact:false}).inputValue(),'电脑上未确认的委派');
  assert.equal((await snapshot()).runs.length,0);
  assert.equal(app.requests.length,0);

  await click(d,'取消');
  await click(view(page),'运行流程');
  await fill(d,'本次目标','列一份周六上午的备选清单');
  await click(d,'确认运行');
  await click(view(page),'编辑后通过');
  await fill(d,'确认稿','电脑上的未提交旧稿');
  const phone=await open(390,844);
  await phone.locator('#tasks-tab').click();
  await view(phone).locator('.task-card').first().click();
  await click(view(phone),'编辑后通过');
  await fill(dialog(phone),'确认稿','手机确认的定稿');
  await click(dialog(phone),'保存并通过');
  await view(phone).getByText('已完成',{exact:true}).waitFor();
  await click(d,'保存并通过');
  await d.locator('.form-error').filter({hasText:/已变化/}).waitFor();
  assert.equal(await d.getByLabel('确认稿',{exact:false}).inputValue(),'电脑上的未提交旧稿');
  const {runs}=await snapshot();
  assert.equal(runs.length,1);
  assert.match(JSON.stringify(runs),/手机确认的定稿/);
  assert.doesNotMatch(JSON.stringify(runs),/电脑上的未提交旧稿|电脑上未确认的委派/);
  assert.deepEqual(errors,[]);
});

test('PMP planning goes from the personal composer to peers, final review and live owner navigation',options,async t=>{
  const app=await fixture(t,req=>{
    const msg=textContent(req);
    if (msg.includes('Form a flat Work team')) return JSON.stringify({
      reply:'内容与风险可以并行梳理。由编辑汇总，你确认后再定稿。',
      plan:{name:'版本发布小组',goal:'准备相册新版的发布简报',lead:'编辑',packages:[
        {owner:'编辑',output:'更新说明',brief:'整理用户看得见的变化',check:'列出使用场景和限制'},
        {owner:'质量工程师',output:'兼容性清单',brief:'核对版本支持范围',check:'逐项标注影响和应对方式'}]}});
    if (msg.includes('Staff only this existing Work package')) return JSON.stringify({
      reply:'请一位同事核对引用，编辑继续负责原稿。',packages:[
        {owner:'资料员',output:'引用表',brief:'按条目整理公告依据',check:'每项注明出处'}]});
    if (msg.includes('Act as a Sub-PM reporting')) return JSON.stringify({reply:'编辑已汇总，等你验收。'});
    return '本次交付草稿，待确认。';
  });
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  await page.locator('#composer textarea').fill('帮我按交付物组队，给相册新版准备简报和兼容性清单。');
  await page.locator('#send').click();
  await click(view(page),'核对分工');
  assert.equal(await dialog(page).getByText('采用并运行').count(),0);
  await dialog(page).getByText(/由 编辑 汇总/).waitFor();
  await capture(page,'pmp-charter');
  await click(dialog(page),'保存分工');
  await click(view(page),'Sub-PM 分工');
  const selected=dialog(page).getByRole('combobox',{name:'工作包'});
  assert.equal(await selected.locator('option').count(),2);
  await click(dialog(page),'交给 Sub-PM');
  await view(page).locator('#member-input').fill('请增加资料员核对更新说明的出处。');
  await click(view(page),'发送消息');
  await click(view(page),'核对分工');
  await dialog(page).locator('p.prose').filter({hasText:'每项注明出处'}).waitFor();
  assert.equal(await page.locator('#work-toast').isVisible(),false);
  await capture(page,'pmp-sub-pm');
  await click(dialog(page),'保存分工');
  await view(page).getByRole('button',{name:'运行流程'}).waitFor();
  const state=await (await web.query('/api/work')).json();
  assert.equal(state.runs.length,0);
  assert.equal(state.teams[0].roles.length,3);
  await capture(page,'pmp-flow');
  await click(view(page),'运行流程');
  await click(dialog(page),'确认运行');
  await view(page).getByRole('button',{name:'确认通过'}).waitFor();
  await click(rail(page),'任务总览');
  await click(view(page),'分工与阻塞');
  await view(page).getByText('等你验收',{exact:true}).waitFor();
  await capture(page,'pmp-duties');
  const phone=await open(390,844);
  await phone.locator('#tasks-tab').click();
  await click(view(phone),'分工与阻塞');
  await capture(phone,'pmp-phone');
  await click(view(phone),'查看步骤');
  await view(phone).getByRole('button',{name:'Sub-PM 简报'}).last().click();
  await view(phone).getByText('当前交接',{exact:true}).waitFor();
  assert.equal(await phone.locator('#tasks-tab').getAttribute('aria-pressed'),'true');
  await view(phone).locator('#member-input').fill('还有什么需要我决定？');
  await click(view(phone),'发送消息');
  await view(phone).getByText('编辑已汇总，等你验收。',{exact:true}).waitFor();
  await capture(phone,'pmp-phone-report');
  await click(view(phone),'返回任务');
  await click(view(phone),'确认通过');
  const checks=await dialog(phone).locator('.input-checks').innerText();
  assert.match(checks,/更新说明 · 列出使用场景和限制/);
  assert.match(checks,/兼容性清单 · 逐项标注影响和应对方式/);
  assert.doesNotMatch(checks,/每项注明出处/);
  await capture(phone,'pmp-phone-checks');
  await click(dialog(phone),'确认并继续');
  await view(phone).getByText('已完成',{exact:true}).waitFor();
  assert.deepEqual(errors,[]);
});

test('a scoped planning clarification on mobile keeps the independent new-request draft',options,async t=>{
  const app=await fixture(t,req=>{
    if (!textContent(req).includes('一页即可')) return JSON.stringify({reply:'需要几页？'});
    return JSON.stringify({reply:'交给编辑即可。',plan:{
      name:'周报小组',goal:'一页周报',lead:'编辑',
      packages:[{owner:'编辑',output:'周报',check:'控制在一页内'}]
    }});
  });
  const {open,web,errors}=await launch(t,app);
  const page=await open(390,844);
  await page.locator('#composer textarea').fill('帮我按交付物组队，整理周报');
  await page.locator('#send').click();
  await view(page).getByText('需要几页？',{exact:true}).waitFor();
  await view(page).locator('#member-input').fill('PRIVATE_NEXT_REQUEST');
  await click(view(page),'补充条件');
  await fill(dialog(page),'补充条件','一页即可');
  await click(dialog(page),'提交补充');
  await click(view(page),'核对分工');
  await dialog(page).getByText(/由 编辑 直接交付/).waitFor();
  const msg=textContent(app.requests.at(-1));
  assert.match(msg,/整理周报/);
  assert.match(msg,/需要几页/);
  assert.doesNotMatch(msg,/PRIVATE_NEXT_REQUEST/);
  await click(dialog(page),'返回');
  assert.equal(await view(page).locator('#member-input').inputValue(),'PRIVATE_NEXT_REQUEST');
  const data=await (await web.query('/api/work')).json();
  assert.equal(data.teams.length+data.runs.length,0);
  assert.equal(data.turns[1].refines,data.turns[0].id);
  assert.deepEqual(errors,[]);
});

test('PMP manual setup, skills and individual acceptance work on a narrow screen without model requests',options,async t=>{
  const app=await fixture(t,()=>assert.fail('unexpected model turn'));
  const {open,web,errors}=await launch(t,app);
  const page=await open(390,844);
  await click(page.locator('#team-start'),'PMP 组队');
  await click(view(page),'管理技能');
  await dialog(page).getByText('pmp-flow-control',{exact:true}).waitFor();
  await click(dialog(page),'完成');
  await click(view(page),'手动分工');
  await fill(dialog(page),'团队名称','行程规划');
  await fill(dialog(page),'交付目标','安排两天的周末行程');
  await fill(dialog(page),'负责人','向导');
  await fill(dialog(page),'交付物','路线图');
  await fill(dialog(page),'验收标准','列出景点之间的交通');
  await click(dialog(page),'添加交付');
  const last=dialog(page).locator('.pmp-entry').last();
  await fill(last,'负责人','预算员');
  await fill(last,'交付物','费用清单');
  await fill(last,'验收标准','区分已知支出和预留费用');
  await last.getByRole('radio').check();
  await capture(page,'pmp-phone-form');
  await click(dialog(page),'保存分工');
  await view(page).getByRole('button',{name:'运行流程'}).waitFor();
  const state=await (await web.query('/api/work')).json();
  assert.equal(state.teams[0].flows[0].steps.at(-1).role,state.teams[0].roles[1].id);
  assert.equal(state.runs.length+state.turns.length+app.requests.length,0);
  assert.deepEqual(errors,[]);
});

test('a pending PMP save cannot dismiss the next draft or move the user back to flows',options,async t=>{
  const app=await fixture(t,()=>assert.fail('unexpected model turn'));
  const {open,web,errors}=await launch(t,app);
  const page=await open();
  await click(page.locator('#team-start'),'PMP 组队');
  await click(view(page),'手动分工');
  const d=dialog(page);
  await fill(d,'团队名称','行程规划');
  await fill(d,'交付目标','整理周末建议');
  await fill(d,'负责人','向导');
  await fill(d,'交付物','路线图');
  await fill(d,'验收标准','列出交通选项');
  const release=await holdWork(page,web,'POST');
  try {
    await click(d,'保存分工');
    await page.locator('#work-dialog[aria-busy]').waitFor();
    await page.keyboard.press('Escape');
    await click(view(page),'手动分工');
    await fill(d,'团队名称','第二份草稿');
  } finally {
    release();
  }
  await page.locator('#work-dialog[aria-busy]').waitFor({state:'detached'});
  assert.equal(await view(page).getAttribute('data-page'),'staff');
  assert.equal(await d.getByLabel('团队名称').inputValue(),'第二份草稿');
  const state=await (await web.query('/api/work')).json();
  assert.deepEqual(state.teams.map(item=>item.name),['行程规划']);
  assert.equal(state.runs.length+state.turns.length+app.requests.length,0);
  assert.deepEqual(errors,[]);
});
