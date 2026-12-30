import assert from 'node:assert/strict';
import {test} from 'node:test';
import {waitFor} from './fixture.mjs';
import {setup} from './model_fixture.mjs';
import {priceText} from '../web/model-price.js';

const chat='/v1/chat/completions', messages='/v1/messages';

test('模型页价格展示：缓存读/写与 5 分钟 / 1 小时单价有值才显示', () => {
  const cash = value => '$' + value;
  const text = zh => zh;
  assert.equal(priceText({pricing: 'free'}, cash, text), '免费');
  assert.equal(priceText({pricing: 'unlisted', cost: {input: 1, output: 2}}, cash, text), '未提供价格');
  assert.equal(priceText({pricing: 'published', cost: {input: 1.2, output: 3.5}}, cash, text),
    '$1.2 / $3.5 每百万输入 / 输出 token');
  const full = priceText({pricing: 'published',
    cost: {input: 1.2, output: 3.5, cacheRead: 0.3, cacheWrite: 3.75, cacheWrite5m: 2, cacheWrite1h: 4}}, cash, text);
  assert.match(full, /缓存读取 \$0\.3/);
  assert.match(full, /缓存写入 \$3\.75/);
  assert.match(full, /缓存写入 5 分钟 \$2/);
  assert.match(full, /缓存写入 1 小时 \$4/);
  assert.doesNotMatch(priceText({pricing: 'published', cost: {input: 1.2, output: 3.5}}, cash, text), /缓存/);
});

test('catalog, per-account atomic allowance, streamed accounting and upstream isolation',
 {timeout:120000},async t=>{
  const f=await setup(t);
  const {send,calls}=f;
  const {cookie}=await f.browser();
  const {token,id}=await f.enroll(cookie,'Agent');
  const accountB=await f.browser(73);
  const path='/api/models/providers/kiana?types=chat';
  const reference=await send('/api/models/providers/deepseek?types=chat');
  assert.equal(reference.status,200);
  assert.ok(Number.isFinite(Date.parse(reference.headers.get('last-modified'))));
  const saved=reference.headers.get('etag');
  assert.ok(saved);
  const items=(await reference.json()).models;
  assert.ok(items.length>0);
  assert.ok(items.every(m=>m.type==='chat'&&m.provider==='deepseek'&&!m.headers));
  assert.equal((await send('/api/models/providers/deepseek?types=chat',
    {headers:{'if-none-match':saved}})).status,304);
  assert.equal((await send('/api/models/providers/unknown-provider')).status,404);
  assert.deepEqual((await (await send('/api/models/providers/kiana?types=image')).json()).models,[]);
  const catalog=await send(path);
  assert.equal(catalog.status,200);
  const etag=catalog.headers.get('etag');
  assert.ok(etag);
  const rows=(await catalog.json()).models;
  assert.equal(rows.length,4);
  assert.equal(rows[0].contextWindow,98304);
  assert.equal(rows[0].baseUrl,f.origin+'/v1');
  assert.equal(rows[1].baseUrl,f.origin);
  assert.equal(rows[0].thinkingLevelMap.medium,'medium');
  assert.equal(rows[0].cost.output,3.5);
  assert.doesNotMatch(JSON.stringify(rows),/MODEL_KEY|operator-key|endpoint/);
  assert.equal((await send(path,{headers:{'If-None-Match':etag}})).status,304);
  const data={model:'sky-chat',messages:[{role:'user',content:'PRIVATE_USER_PROMPT'}]};
  assert.equal((await send(chat,{data})).status,403);
  assert.equal((await send(chat,{data,headers:{origin:f.origin}})).status,401);
  assert.equal((await send(messages,{token,data})).status,400);
  assert.equal((await send(chat,{token,data:{...data,max_tokens:100000}})).status,400);
  assert.equal((await send(chat,{token,data:{...data,n:3}})).status,400);
  assert.equal((await send(messages,{token,data:{...data,model:'sky-msg',max_completion_tokens:2}})).status,400);
  assert.equal(calls.length,0);
  const reply=await send(chat,{token,data:{...data,stream:true,provider:'other',metadata:{key:'private'}},
    headers:{'x-debug':'client-secret'}});
  assert.equal(reply.status,200);
  assert.equal(reply.headers.get('set-cookie'),null);
  assert.equal(reply.headers.get('x-proxy-key'),null);
  assert.match(await reply.text(),/Kiana 对话成功/);
  assert.equal(calls[0].headers.authorization,'Bearer operator-key-do-not-copy');
  assert.equal(calls[0].body.stream_options.include_usage,true);
  assert.equal(calls[0].body.max_tokens,4096);
  assert.equal(calls[0].body.provider,undefined);
  assert.equal(calls[0].body.metadata,undefined);
  assert.ok(!JSON.stringify(calls).includes(token));
  assert.ok(!JSON.stringify(calls).includes('client-secret'));
  const other=await send(messages,{headers:{'x-api-key':token},data:{...data,model:'sky-msg',stream:true}});
  assert.equal(other.status,200);
  assert.match(await other.text(),/Kiana 消息成功/);
  assert.equal(calls[1].headers['x-api-key'],'operator-key-do-not-copy');
  assert.equal(calls[1].headers['authorization'],undefined);
  assert.equal(calls[1].url,messages);
  const usage=async opts=>(await (await send('/api/usage',opts)).json()).today;
  await waitFor(async()=> (await usage({cookie})).succeeded===2);
  assert.deepEqual(await usage({token}),{requests:2,succeeded:2,inputTokens:24,outputTokens:7,unmetered:0});
  for(const content of ['FAIL_KEY','REDIRECT_KEY']){
    const bad=await send(chat,{token,data:{...data,messages:[{role:'user',content}]}});
    assert.equal(bad.status,502);
    assert.doesNotMatch(await bad.text(),/operator-key|PRIVATE/);
  }
  const race=await Promise.all(Array.from({length:4},()=>send(chat,{token,data})));
  assert.deepEqual(race.map(r=>r.status).sort(),[200,429,429,429]);
  assert.equal(calls.length,5);
  const rejected=race.find(r=>r.status===429);
  assert.equal(rejected.headers.get('x-kiana-quota-notice'),'daily');
  assert.equal(Number(rejected.headers.get('x-kiana-quota-reset-at'))%86400000,0);
  const limited=await rejected.json();
  assert.equal(limited.error.code,'kiana_daily_limit');
  assert.match(limited.error.message,/额度已用完/);
  assert.equal((await usage({cookie:accountB.cookie})).requests,0);
  assert.equal((await send(chat,{cookie:accountB.cookie,data})).status,200);
  await waitFor(async()=> (await usage({cookie:accountB.cookie})).outputTokens===4);
  assert.equal((await usage({cookie})).requests,5);
  assert.equal((await send('/api/devices/'+id,{cookie,method:'DELETE'})).status,204);
  assert.equal((await send(chat,{data,token})).status,401);
  assert.doesNotMatch(f.log(),/operator-key-do-not-copy|PRIVATE_USER_PROMPT/);
});


test('the enrolled CLI uses hosted models, honors allowance, and hides them on logout',
  {skip:!process.env.KIANA_TEST_BIN,timeout:180000},async t=>{
  const {terminal}=await import('./terminal.mjs');
  const {execFile}=await import('node:child_process');
  const {promisify}=await import('node:util');
  const {fileURLToPath}=await import('node:url');
  const {readFileSync,writeFileSync}=await import('node:fs');
  const {join}=await import('node:path');
  const f=await setup(t,2);
  const user=await f.browser();
  const cli=terminal(t,f.origin,'Model CLI');
  const list=()=>cli.call(['--list-models','sky-chat']);
  assert.doesNotMatch(await list(),/sky-chat/);
  const device=await cli.login(f,user);
  const first=await list();
  assert.match(first,/sky-chat/);
  assert.match(first,/kiana/);
  const cache=readFileSync(join(cli.dir,'models-store.json'),'utf8');
  assert.match(cache,/sky-chat/);
  assert.match(cache,/etag/i);
  assert.ok(!cache.includes(device.token));
  // A fresh TTL on a previous service must never hide the current catalog.
  const stale=cache.replaceAll(f.origin, 'http://127.0.0.1:1').replaceAll('sky-chat','stale-chat');
  assert.match(stale,/stale-chat/);
  writeFileSync(join(cli.dir,'models-store.json'),stale);
  assert.match(await list(),/sky-chat/);
  assert.doesNotMatch(readFileSync(join(cli.dir,'models-store.json'),'utf8'),/stale-chat/);
  await promisify(execFile)('python3',['-B',fileURLToPath(new URL('hosted_model.py',import.meta.url)),
    process.env.KIANA_TEST_BIN],{cwd:cli.cwd,env:{...cli.env,TERM:'xterm-256color'},timeout:80000});
  assert.equal(f.calls.length,1);
  assert.match(await cli.call(['--model','kiana/sky-msg','-p','messages']),/Kiana 消息成功/);
  assert.equal(f.calls.length,2);
  await waitFor(async()=> (await (await f.send('/api/usage',{token:device.token})).json()).today.succeeded===2);
  const usage=JSON.parse(await cli.call(['devices','usage','--json']));
  assert.equal(usage.limit,2);
  assert.equal(usage.today.inputTokens,24);
  assert.equal(usage.today.outputTokens,7);
  const limited=cli.run(['--model','kiana/sky-chat','-p','quota']);
  limited.child.stdin.end();
  await waitFor(()=>limited.child.exitCode!==null,28000);
  assert.notEqual(await limited.done,0);
  assert.match(limited.out+limited.err,/额度已用完/);
  assert.doesNotMatch(limited.out+limited.err,/正在第 .* 次重试/);
  assert.doesNotMatch(limited.out+limited.err,/"error":|kds1\.|operator-key/);
  assert.equal(f.calls.length,2);
  // Exhausting hosted calls must not block local credentials or inject a
  // device bearer into a user's own endpoint.
  writeFileSync(join(cli.dir,'models.json'),JSON.stringify({providers:{own:{
    api:'openai-completions',baseUrl:f.upstream+'/v1',apiKey:'private-test-key',discoverModels:false,
    models:[{id:'private-chat',name:'Own',contextWindow:32000,maxTokens:4096}]
  }}}));
  const all=await cli.call(['--list-models']);
  assert.match(all,/sky-chat/);
  assert.match(all,/private-chat/);
  assert.match(await cli.call(['--model','own/private-chat','-p','use my own']),/Kiana 对话成功/);
  assert.equal(f.calls[2].headers.authorization,'Bearer private-test-key');
  assert.equal(f.calls[2].body.model,'private-chat');
  assert.equal(JSON.parse(await cli.call(['devices','usage','--json'])).today.requests,2);
  await cli.call(['devices','logout','--local']);
  const remaining=await cli.call(['--list-models']);
  assert.doesNotMatch(remaining,/sky-chat|sky-msg/);
  assert.match(remaining,/private-chat/);
});
