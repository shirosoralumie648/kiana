import assert from 'node:assert/strict';
import {test} from 'node:test';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {startCloud,waitFor} from './fixture.mjs';

const chat='/v1/chat/completions', messages='/v1/messages';

export async function setup(t,limit=5) {
  const calls=[];
  const upstream=createServer(async(req,res)=>{
    const chunks=[];
    for await(const part of req)chunks.push(part);
    const body=JSON.parse(Buffer.concat(chunks));
    calls.push({headers:req.headers,url:req.url,body});
    const text=JSON.stringify(body.messages);
    if(text.includes('FAIL_KEY')){
      res.writeHead(401,{'content-type':'application/json'});
      return res.end('{"error":"operator-key-do-not-copy"}');
    }
    if(text.includes('REDIRECT_KEY')){
      res.writeHead(307,{location:chat});
      return res.end();
    }
    res.writeHead(200,{'content-type':body.stream?'text/event-stream':'application/json',
      'set-cookie':'upstream-secret=true','x-proxy-key':'operator-key-do-not-copy'});
    const usage={prompt_tokens:17, completion_tokens:4, total_tokens:21};
    if(!body.stream){
      if(req.url===messages)return res.end(JSON.stringify({
        content:[{type:'text',text:'hello'}],usage:{input_tokens:7,output_tokens:3}}));
      return res.end(JSON.stringify({choices:[{message:{role:'assistant',content:'hello'}}],usage}));
    }
    const event=(item,type='')=>res.write((type?'event: '+type+'\n':'')+'data: '+JSON.stringify(item)+'\n\n');
    if(req.url===messages){
      const emit=(type,rest)=>event({type,...rest},type);
      emit('message_start',{message:{id:'msg_1',model:body.model,type:'message',role:'assistant',
        content:[],usage:{input_tokens:7,output_tokens:0}}});
      emit('content_block_start',{index:0,content_block:{type:'text',text:''}});
      emit('content_block_delta',{index:0,delta:{type:'text_delta',text:'Kiana 消息成功'}});
      emit('content_block_stop',{index:0});
      emit('message_delta',{delta:{stop_reason:'end_turn',stop_sequence:null},usage:{output_tokens:3}});
      emit('message_stop',{});
      return res.end();
    }
    const common={id:'chatcmpl-1',created:1700000000,model:body.model,object:'chat.completion.chunk'};
    event({...common,choices:[{index:0,delta:{role:'assistant',content:'Kiana 对话成功'},finish_reason:null}]});
    event({...common,choices:[{index:0,delta:{},finish_reason:'stop'}]});
    event({...common,choices:[],usage});
    res.end('data: [DONE]\n\n');
  });
  upstream.listen(0,'127.0.0.1');
  await once(upstream,'listening');
  t.after(()=>{upstream.closeAllConnections();upstream.close();});
  const origin='http://127.0.0.1:'+upstream.address().port;
  const common={contextWindow:98304,maxTokens:4096,secret:'MODEL_KEY_TEST',cost:{input:1.2,output:3.5}};
  const models=[{...common,id:'sky-chat',name:'Sky Chat',api:'openai-completions',endpoint:origin+chat,
    thinkingLevelMap:{off:null,low:'low',medium:'medium',high:'high'}},
    {...common,id:'sky-msg',name:'Sky Messages',api:'anthropic-messages',endpoint:origin+messages}];
  const f=await startCloud(t,{MODEL_KEY_TEST:'operator-key-do-not-copy',
     MODEL_REQUESTS_PER_DAY:String(limit), MODEL_CATALOG:JSON.stringify(models)});
  return {...f,calls,upstream:origin};
}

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
  assert.equal(rows.length,2);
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
  const limited=await race.find(r=>r.status===429).json();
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
