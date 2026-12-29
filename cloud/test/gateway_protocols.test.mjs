import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {test} from 'node:test';
import {waitFor} from './fixture.mjs';
import {setup} from './model_fixture.mjs';
import {terminal} from './terminal.mjs';

const messages=[{role:'user',content:'How many?'}];
const gem='/v1beta/models/sky-gemini:';
const google={contents:[{role:'user',parts:[{text:'Hi'}]}]};
const responses={model:'sky-responses',input:'fixture',reasoning:{summary:'auto'}};
const cases=[
  ['openai-completions','/v1/chat/completions',{model:'sky-chat',messages},17,4,34],
  ['anthropic-messages','/v1/messages',{model:'sky-msg',messages},7,3,19],
  ['openai-responses','/v1/responses',responses,11,5,31],
  ['google-generative-ai',gem+'generateContent',google,9,5,28]
];

test('one account allowance covers four streamed and four JSON calls and the usage page',
  {timeout:120000},async t=>{
    const f=await setup(t,8);
    const {cookie}=await f.browser();
    const {token}=await f.enroll(cookie,'Gateway');
    const rows=(await (await f.send('/api/models/providers/kiana')).json()).models;
    assert.deepEqual(rows.map(m=>m.api),cases.map(([api])=>api));
    assert.deepEqual(rows.map(m=>m.baseUrl),['/v1','','/v1','/v1beta'].map(path=>f.origin+path));
    assert.doesNotMatch(JSON.stringify(rows),/actual-gemini|operator-key|MODEL_KEY/);
    for(const [path,data] of [
      ['/v1/responses',{...responses,max_output_tokens:4097}],
      ['/v1/responses',{...responses,previous_response_id:'private'}],
      ['/v1/responses',{...responses,model:'sky-msg'}],
      [gem+'generateContent',{...google,generationConfig:{maxOutputTokens:4097}}],
      [gem+'generateContent',{...google,generation_config:{candidate_count:2}}],
      [gem+'generateContent',{...google,model:'sky-chat'}],
      ['/v1/messages',{model:'sky-msg',messages,max_tokens:4097}],
      ['/v1/chat/completions',{model:'sky-chat',messages,max_completion_tokens:4097}]
    ])assert.equal((await f.send(path,{token,data})).status,400,path);
    const headers={'x-goog-api-key':token};
    assert.equal((await f.send(gem+'generateContent',{token,headers,data:google})).status,401);
    assert.equal((await f.send(gem+'generateContent?key=rejected',{token,data:google})).status,404);
    assert.equal(f.calls.length,0);
    const details=[];
    for(const [api,base,data,input,output,cost] of cases){
      for(const stream of [false,true]){
        const isGoogle=data===google;
        const path=isGoogle&&stream?gem+'streamGenerateContent?alt=sse':base;
        const payload={...data,api_key:'client-credential',provider:'other',store:true};
        if(!isGoogle)payload.stream=stream;
        const response=await f.send(path,{data:payload,...(isGoogle?{headers}:{token})});
        assert.equal(response.status,200,path);
        assert.equal(response.headers.get('content-type'),stream?'text/event-stream':'application/json');
        assert.equal(response.headers.get('set-cookie'),null);
        const requestId=response.headers.get('x-kiana-request-id');
        assert.match(requestId,/^[A-Za-z0-9_-]{43}$/,path);
        if(stream){
          assert.equal(response.headers.get('x-kiana-cost-micros'),null,path);
        }else{
          assert.equal(response.headers.get('x-kiana-cost-micros'),String(cost),path);
          assert.match(response.headers.get('x-kiana-price-version'),/^[A-Za-z0-9_-]{43}$/,path);
          assert.equal(response.headers.get('x-kiana-cost-estimated'),null,path);
        }
        details.push({id:requestId,api,stream,cost,input,output});
        if(stream)assert.match(await response.text(),/data: /);
        else assert.ok(await response.json());
        const call=f.calls.at(-1);
        assert.equal(call.body.api_key,undefined);
        assert.equal(call.body.provider,undefined);
        assert.equal(call.url,path.replace('sky-gemini','actual-gemini'));
        if(isGoogle){
          assert.equal(call.body.generationConfig.maxOutputTokens,4096);
          assert.equal(call.headers['x-goog-api-key'],'operator-key-do-not-copy');
          assert.equal(call.headers.authorization,undefined);
        }else if(data===responses){
          assert.equal(call.body.max_output_tokens,4096);
          assert.equal(call.body.store,false);
          assert.equal(call.body.reasoning.summary,'auto');
          assert.equal(call.headers.authorization,'Bearer operator-key-do-not-copy');
        }else assert.equal(call.body.max_tokens,4096);
      }
    }
    for(const [,path,data] of cases){
      const denied=await f.send(path,{token,data});
      assert.equal(denied.status,429,path);
      assert.equal((await denied.json()).error.code,'kiana_daily_limit');
    }
    assert.equal(f.calls.length,8);
    assert.ok(!JSON.stringify(f.calls).includes(token));
    const usage=await waitFor(async()=>{
      const u=await (await f.send('/api/usage',{token})).json();
      return u.today.succeeded===8&&u;
    });
    assert.deepEqual(usage.today,{requests:8,succeeded:8,inputTokens:88,outputTokens:34,unmetered:0});
    for(const [api,,,input,output] of cases){
      assert.deepEqual(usage.byProtocol.find(row=>row.api===api),{
        api,requests:2,succeeded:2,inputTokens:input*2,outputTokens:output*2,unmetered:0});
    }
    for(const {id,api,stream,cost,input,output} of details){
      const detail=await waitFor(async()=>{
        const row=await (await f.send('/api/requests/'+id,{cookie})).json();
        return row.finish&&row.finish!=='pending'&&row;
      });
      assert.equal(detail.costMicros,cost,api+(stream?' stream':''));
      assert.equal(detail.costEstimated,0,api);
      assert.equal(detail.inputTokens,input,api);
      assert.equal(detail.outputTokens,output,api);
    }
    if(process.env.KIANA_PLAYWRIGHT){
      const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
      const chrome=await chromium.launch({executablePath:process.env.KIANA_CHROME,headless:true});
      t.after(()=>chrome.close());
      const page=await chrome.newPage({viewport:{width:360,height:740}});
      const [name,value]=cookie.split('=');
      await page.context().addCookies([{name,value,url:f.origin}]);
      await page.goto(f.origin+'/usage');
      await page.locator('#breakdown').waitFor({state:'visible'});
      const names=await page.locator('#protocols dt').allTextContents();
      assert.deepEqual(names.sort(),['Chat Completions','Gemini','Messages','Responses']);
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true);
    }
  });

test('anthropic messages 的 cache_creation 5 分钟 / 1 小时分桶落库到请求明细', {timeout:120000}, async t => {
  const f = await setup(t, 2, {MODEL_FIXTURE_COST: {input: 1.2, output: 3.5, cacheRead: 0.3, cacheWrite: 3.75,
    cacheWrite5m: 2, cacheWrite1h: 4}});
  const {cookie} = await f.browser();
  const {token} = await f.enroll(cookie, 'Cache buckets');
  const response = await f.send('/v1/messages', {token, data: {
    model: 'sky-msg', messages: [{role: 'user', content: 'CACHE_CREATION_FIXTURE'}]}});
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('x-kiana-cost-micros'), '35');
  const id = response.headers.get('x-kiana-request-id');
  await response.text();
  const detail = await waitFor(async () => {
    const row = await (await f.send('/api/requests/' + id, {cookie})).json();
    return row.finish && row.finish !== 'pending' && row;
  });
  assert.equal(detail.inputTokens, 7);
  assert.equal(detail.outputTokens, 3);
  assert.equal(detail.cacheWriteTokens, 5);
  assert.equal(detail.cacheWrite5mTokens, 2);
  assert.equal(detail.cacheWrite1hTokens, 3);
  assert.equal(detail.costMicros, 35);
  assert.equal(detail.costEstimated, 0);
  const listed = (await (await f.send('/api/models/providers/kiana')).json()).models.find(item => item.id === 'sky-msg');
  const expected = {...listed.cost};
  if (listed.searchCostPer1000 !== undefined) expected.searchCostPer1000 = listed.searchCostPer1000;
  assert.deepEqual(JSON.parse(detail.priceSnapshot), expected);
});

test('an enrolled CLI uses the advertised native protocols with no operator credentials',
  {skip:!process.env.KIANA_TEST_BIN,timeout:120000},async t=>{
    const f=await setup(t,2);
    const cli=terminal(t,f.origin,'Protocol client');
    const device=await cli.login(f,await f.browser());
    assert.match(await cli.call(['--model','kiana/sky-responses','-p','hello']),/Kiana Responses 成功/);
    assert.match(await cli.call(['--model','kiana/sky-gemini','-p','hello']),/Kiana Gemini 成功/);
    assert.deepEqual(f.calls.map(c=>c.url),['/v1/responses','/v1beta/models/actual-gemini:streamGenerateContent?alt=sse']);
    assert.ok(!JSON.stringify(f.calls).includes(device.token));
    assert.doesNotMatch(readFileSync(join(cli.dir,'models-store.json'),'utf8'),/operator-key|kds1\.|actual-gemini/);
    await waitFor(async()=> (await (await f.send('/api/usage',{token:device.token})).json()).today.succeeded===2);
    const usage=JSON.parse(await cli.call(['devices','usage','--json']));
    const report=await cli.call(['devices','usage']);
    assert.match(report,/Gemini +1 次 +成功 1 次 +输入 9 token +输出 5 token/);
    assert.match(report,/Responses +1 次 +成功 1 次 +输入 11 token +输出 5 token/);
    assert.deepEqual(usage.byProtocol.map(item=>item.api),['google-generative-ai','openai-responses']);
  });


test('upstream rate limit preserves only a validated retry hint for both response modes',
  {timeout:120000},async t=>{
    const f=await setup(t,100);
    const {cookie}=await f.browser();
    const {token}=await f.enroll(cookie,'Retry hint');
    const date='Sat, 06 Nov 2094 08:49:37 GMT';
    for(const stream of [false,true]){
      for(const [hint,expected] of [['6','6'],['60','60'],['300','300'],['0006','6'],
        ['18446744073709551616','18446744073709551616'],
        [date,date],['Sunday, 06-Nov-94 08:49:37 GMT','Sunday, 06-Nov-94 08:49:37 GMT'],
        ['Sun Nov  6 08:49:37 1994','Sun Nov  6 08:49:37 1994'],['missing','2'],['not-a-date','2'],['1.5','2'],['-1','2']]){
        const before=f.calls.length;
        const data={model:'sky-chat',stream,messages:[{role:'user',content:'RETRY_HINT_FIXTURE:'+hint}]};
        const response=await f.send('/v1/chat/completions',{token,data});
        assert.equal(response.status,429);
        assert.equal(response.headers.get('retry-after'),expected);
        assert.equal(response.headers.get('x-upstream-secret'),null);
        assert.doesNotMatch(await response.text(),/private upstream detail/);
        assert.equal(f.calls.length,before+1);
      }
    }
    const failure=await f.send('/v1/chat/completions',{token,data:{model:'sky-chat',
      messages:[{role:'user',content:'RETRY_503_FIXTURE:60'}]}});
    assert.equal(failure.status,502);
    assert.equal(failure.headers.get('retry-after'),null);
    const success=await f.send('/v1/chat/completions',{token,data:{model:'sky-chat',messages}});
    assert.equal(success.status,200);
    assert.equal(success.headers.get('retry-after'),null);
  });
