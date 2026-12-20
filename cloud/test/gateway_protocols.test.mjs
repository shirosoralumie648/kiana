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
  ['openai-completions','/v1/chat/completions',{model:'sky-chat',messages},17,4],
  ['anthropic-messages','/v1/messages',{model:'sky-msg',messages},7,3],
  ['openai-responses','/v1/responses',responses,11,5],
  ['google-generative-ai',gem+'generateContent',google,9,5]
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
    for(const [api,base,data] of cases){
      for(const stream of [false,true]){
        const isGoogle=data===google;
        const path=isGoogle&&stream?gem+'streamGenerateContent?alt=sse':base;
        const payload={...data,api_key:'client-credential',provider:'other',store:true};
        if(!isGoogle)payload.stream=stream;
        const response=await f.send(path,{data:payload,...(isGoogle?{headers}:{token})});
        assert.equal(response.status,200,path);
        assert.equal(response.headers.get('content-type'),stream?'text/event-stream':'application/json');
        assert.equal(response.headers.get('set-cookie'),null);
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
