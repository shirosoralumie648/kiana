import {test} from 'node:test';
import assert from 'node:assert/strict';
import {setup} from './model_fixture.mjs';
import {trialEvent,trialRequest} from '../web/model-trial.js';

test('model trials use four fixed gateway paths and bounded provider payloads',()=>{
  for(const [api,target] of [
    ['openai-completions','/v1/chat/completions'],
    ['anthropic-messages','/v1/messages'],
    ['openai-responses','/v1/responses'],
    ['google-generative-ai','/v1beta/models/local-alias:streamGenerateContent?alt=sse']
  ]) {
    const [path,body]=trialRequest({id:'local-alias',api,maxTokens:800},'local fixture');
    assert.equal(path,target);
    assert.match(JSON.stringify(body),/local fixture/u);
    assert.match(JSON.stringify(body),/512/u);
  }
  assert.equal(trialEvent('openai-completions',{choices:[{delta:{content:'A'}}]}).text,'A');
  assert.equal(trialEvent('anthropic-messages',{delta:{type:'text_delta',text:'B'}}).text,'B');
  assert.equal(trialEvent('openai-responses',{type:'response.output_text.delta',delta:'C'}).text,'C');
  assert.equal(trialEvent('google-generative-ai',{candidates:[{content:{parts:[{text:'D'},{thought:true,text:'hidden'}]}}]}).text,'D');
});

test('all configured structured-output protocols share PM validation and quota errors remain safe',
  {timeout:120000},async t=>{
  const cloud=await setup(t,15,{MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'requests',fiveHour:4})});
  const owner=await cloud.browser();
  const catalog=await (await cloud.send('/api/models/providers/kiana')).json();
  assert.equal(catalog.models.length,4);
  assert.ok(catalog.models.every(model=>model.structuredOutput));
  assert.doesNotMatch(JSON.stringify(catalog),/MODEL_KEY_TEST|operator-key-do-not-copy/u);
  assert.ok(!JSON.stringify(catalog).includes(cloud.upstream));
  let index=0;
  const pm=action=>cloud.send('/api/pm',{...owner,data:{id:'fixture-'+(++index),action}});
  for(const [model,path] of [
    ['sky-chat','/v1/chat/completions'],['sky-msg','/v1/messages'],
    ['sky-responses','/v1/responses'],['sky-gemini','/v1beta/models/actual-gemini:generateContent']
  ]) {
    const selected=await pm({type:'model',model});
    assert.equal(selected.status,200);
    const snapshot=await selected.json();
    assert.equal(snapshot.effectiveModel,model);
    assert.equal(snapshot.plannerAvailable,true);
    const reply=await pm({type:'message',text:'PROTOCOL_PLAN_FIXTURE'});
    assert.equal(reply.status,200);
    assert.match(await reply.text(),/PORTABLE_PLANNING_REPLY/u);
    assert.equal(cloud.calls.at(-1).url,path);
    if (model==='sky-responses') assert.match(reply.headers.get('X-Kiana-Quota-Notice'),/five_hour-75/u);
  }
  assert.equal((await pm({type:'model',model:'unknown'})).status,409);
  const blocked=await pm({type:'message',text:'PROTOCOL_PLAN_FIXTURE'});
  assert.equal(blocked.status,429);
  assert.equal(blocked.headers.get('X-Kiana-Quota-Notice'),'five_hour');
  assert.ok(Number(blocked.headers.get('X-Kiana-Quota-Reset-At')) > Date.now());
  assert.equal((await blocked.json()).error.window,'five_hour');
  assert.equal(cloud.calls.length,4);
});

test('PM upstream errors are sanitized and do not persist provider text',
  {timeout:120000},async t=>{
  const cloud=await setup(t,15);
  const owner=await cloud.browser();
  const pm=(id,action)=>cloud.send('/api/pm',{...owner,data:{id,action}});
  assert.equal((await pm('select',{type:'model',model:'sky-chat'})).status,200);
  const failed=await pm('failure',{type:'message',text:'UPSTREAM_ERROR_FIXTURE'});
  assert.equal(failed.status,502);
  assert.deepEqual(await failed.json(),{error:'pm_model_upstream_error'});
  const snapshot=await (await cloud.send('/api/pm',owner)).text();
  assert.doesNotMatch(snapshot,/fixture diagnostic|UPSTREAM_ERROR_FIXTURE/u);
});
