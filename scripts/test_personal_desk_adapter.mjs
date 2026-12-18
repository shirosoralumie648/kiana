// Compare resolved adapter options with requests received by a loopback provider.
// No vendor credentials, paid endpoints or retries against external services.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { promisify } from 'node:util';
import { fixture, textContent } from './personal_desk_fixture.mjs';

function protocolEvents(url) {
  if (url.split('?')[0] === '/v1/messages') {
    return [
      {type:'message_start', message:{id:'msg_a', role:'assistant', model:'pm-test', content:[],
        usage:{input_tokens:10,output_tokens:0}}},
      {type:'content_block_start', index:0, content_block:{type:'text', text:''}},
      {type:'content_block_delta', index:0, delta:{type:'text_delta', text:'FIXED'}},
      {type:'content_block_stop', index:0},
      {type:'message_delta', delta:{stop_reason:'end_turn'}, usage:{input_tokens:10,output_tokens:1}},
      {type:'message_stop'},
    ];
  }
  if (url.startsWith('/v1/responses')) {
    const message = {id:'msg_o', type:'message', role:'assistant'};
    const part = {type:'output_text', text:'FIXED', annotations:[]};
    const done = {...message, status:'completed', content:[part]};
    return [
      {type:'response.created', response:{id:'resp_1', model:'pm-test', status:'in_progress'}},
      {type:'response.output_item.added', item:{...message, status:'in_progress', content:[]}},
      {type:'response.content_part.added', part:{...part, text:''}},
      {type:'response.output_text.delta', delta:'FIXED'},
      {type:'response.output_item.done', item:done},
      {type:'response.completed', response:{id:'resp_1', status:'completed', output:[done],
        usage:{input_tokens:10,output_tokens:1,total_tokens:11}}},
    ];
  }
}

test('trust and PM role select the instructions actually sent to a provider', {timeout:120000}, async t => {
  const {binary,env,cwd,initProject,requests,cli} = await fixture(t,() => 'FIXED');
  await initProject();
  // HOME is the parent of this temporary Git repository. Its rules are
  // distinct from both the per-user agent directory and the Git root.
  for (const [dir,name,body] of [
    [env.KIANA_CODING_AGENT_DIR,'AGENTS.md','TEST_GLOBAL_RULE'],
    [env.HOME,'AGENTS.md','TEST_PARENT_RULE'],
    [cwd,'AGENTS.md','TEST_BASE_RULE'],
    [cwd,'AGENTS.override.md','TEST_OVERRIDE_RULE\n@./guide.md'],
    [cwd,'guide.md','TEST_IMPORTED_RULE'],
    [cwd,'CLAUDE.md','TEST_OTHER_RULE'],
  ]) await writeFile(join(dir,name),body);
  const markers = request => textContent(request).match(/TEST_[A-Z]+_RULE/g) ?? [];
  async function ask(app, ...flags) {
    const before = requests.length;
    const pending = promisify(execFile)(binary,['--offline','--app',app,...flags,'-p','Describe your role.'],
      {cwd,env,timeout:30000});
    pending.child.stdin.end();
    assert.match((await pending).stdout,/FIXED/);
    assert.equal(requests.length,before+1);
    return markers(requests.at(-1));
  }
  assert.deepEqual(await ask('agent','--no-trust-project'),['TEST_GLOBAL_RULE']);
  assert.deepEqual(await ask('agent','--trust-project'),[
    'TEST_GLOBAL_RULE','TEST_PARENT_RULE','TEST_OVERRIDE_RULE','TEST_IMPORTED_RULE',
  ]);
  assert.deepEqual(await ask('agent','--trust-project','--no-context-files'),[]);
  assert.deepEqual(await ask('work','--trust-project'),[]);
  assert.match(textContent(requests.at(-1)),/Project PM Home/);
  assert.match(await cli('-p','Describe your role.'),/FIXED/);
  assert.equal(requests.length,5);
  assert.deepEqual(markers(requests.at(-1)),[]);
  assert.match(textContent(requests.at(-1)),/Personal PM Home/);
});

test('the short work command accepts a model, provider and mode before a local query', async t => {
  const {cli,requests} = await fixture(t);
  for (const flags of [
    ['--model','fixture/pm-test'],['--provider','fixture','--model','pm-test'],
    ['--mode=text'],['--offline','--mode','text'],['desk','--model','fixture/pm-test'],
  ]) {
    const status = JSON.parse(await cli(...flags,'-p','/status --runtime --json'));
    assert.equal(status.model.id,'pm-test');
    assert.equal(status.model.provider,'fixture');
  }
  assert.equal(requests.length,0);
});

test('the Agent describes and sends the actual read format configured for this session', async t => {
  const {binary,cwd,env,requests} = await fixture(t, input =>
    input.messages.some(m => m.role === 'tool') ? 'DONE' :
      {name:'read',args:{path:'sample.txt'}});
  const path = join(env.KIANA_CODING_AGENT_DIR,'settings.json');
  const settings = JSON.parse(await readFile(path,'utf8'));
  await writeFile(join(cwd,'sample.txt'),'Payment number 31279');
  for (const options of [{},{lineNumbers:false,maxOutputBytes:8192}]) {
    await writeFile(path,JSON.stringify({...settings,tools:{read:options}}));
    const start = requests.length;
    const run = promisify(execFile)(binary,
      ['--offline','--app','agent','--tools','read','-p','Read sample.txt'],{cwd,env,timeout:30000});
    run.child.stdin.end();
    assert.match((await run).stdout,/DONE/);
    assert.equal(requests.length,start+2);
    const description = requests[start].tools.find(t => t.function.name === 'read').function.description;
    const numbered = options.lineNumbers !== false;
    assert.equal(description.includes('after the first TAB'),numbered);
    assert.equal(description.includes('8192 bytes'),!numbered);
    const message = requests.at(-1).messages.find(m => m.role === 'tool');
    assert.equal(message.content,(numbered ? '1\t' : '')+'Payment number 31279');
  }
});

test('install reporting and model attribution have distinct policies, including environment overrides', {
  timeout:75000,
}, async t => {
  const names = ['http-referer','x-openrouter-categories','x-openrouter-title'];
  const observed = [];
  const {cli,env,requests} = await fixture(t, () => 'FIXED', (_url,_body,headers) => {
    observed.push(names.filter(key => headers[key] != null));
  });
  const root = env.KIANA_CODING_AGENT_DIR;
  const file = join(root,'models.json');
  const config = JSON.parse(await readFile(file,'utf8'));
  // The compatibility matcher recognizes the OpenRouter marker in a proxy
  // path. Keep the custom provider, host and credentials strictly local.
  config.providers.fixture.baseUrl += '/openrouter.ai';
  await writeFile(file,JSON.stringify(config));
  const check = async (saved,override,enabled) => {
    await writeFile(join(root,'settings.json'),JSON.stringify({
      defaultProvider:'fixture',defaultModel:'pm-test',enableInstallTelemetry:saved,
    }));
    if (override === undefined) delete env.KIANA_TELEMETRY;
    else env.KIANA_TELEMETRY = override;
    const count = requests.length;
    const status = await cli('desk','-p','/status --runtime --json');
    assert.equal(requests.length,count);
    assert.doesNotMatch(status,/DUMMY_SECRET|127\.0\.0\.1|kiana\.dev|PRIVATE_/);
    const {model,telemetry} = JSON.parse(status);
    assert.equal(model.provider,'fixture');
    assert.equal(telemetry.installPreference,saved);
    assert.equal(telemetry.installReportPolicy,'offline');
    assert.equal(telemetry.attributionEnabled,enabled);
    assert.equal(telemetry.attributionSource,override===undefined?'settings':'environment');
    const expected = enabled ? names : [];
    assert.deepEqual(telemetry.attributionHeaders.map(key=>key.toLowerCase()).sort(),expected);
    assert.match(await cli('desk','-p','你好'),/FIXED/);
    assert.equal(requests.length,count+1);
    assert.deepEqual(observed.at(-1),expected);
  };
  await check(true,'0',false);
  await check(false,'on',true);
  await check(true,'PRIVATE_UNRECOGNIZED_VALUE',false);
  await check(true,undefined,true);
  await check(false,undefined,false);
});

test('runtime capabilities match live Chat Completions, Responses and Messages request shapes', async t => {
  const {env, cli, requests} = await fixture(t, () => 'FIXED', protocolEvents);
  const file = join(env.KIANA_CODING_AGENT_DIR, 'models.json');
  const config = JSON.parse(await readFile(file, 'utf8'));
  const provider = config.providers.fixture;
  const baseUrl = provider.baseUrl;
  async function roundtrip(api, compat) {
    provider.api = api;
    provider.baseUrl = api === 'anthropic-messages' ? new URL(baseUrl).origin : baseUrl;
    provider.models[0].compat = compat;
    await writeFile(file, JSON.stringify(config));
    const count = requests.length;
    const status = await cli('desk', '-p', '/status --runtime --json');
    assert.doesNotMatch(status, /DUMMY_SECRET|127\.0\.0\.1|PRIVATE_/);
    const {model, telemetry} = JSON.parse(status);
    assert.equal(model.api, api);
    assert.equal(model.catalogSource, 'define');
    assert.deepEqual(telemetry.exportSignals, []);
    assert.equal(requests.length, count, 'a diagnostic must not call the model');
    assert.match(await cli('desk','-p','你好'), /FIXED/);
    assert.equal(requests.length, count + 1);
    const body = requests.at(-1);
    assert.ok(body.tools.length > 0);
    return {adapter:model.adapter, body};
  }
  for (const enabled of [false, true]) {
    const field = enabled ? 'max_completion_tokens' : 'max_tokens';
    const {adapter, body} = await roundtrip('openai-completions', {
      maxTokensField:field, supportsUsageInStreaming:enabled, supportsStrictMode:enabled,
    });
    assert.equal(adapter.outputLimitField, field);
    assert.equal(adapter.supportsUsageInStreaming, enabled);
    assert.equal(adapter.supportsStrictTools, enabled);
    assert.equal(body.stream_options?.include_usage ?? false, enabled);
    assert.equal(Object.hasOwn(body.tools[0].function, 'strict'), enabled);
    assert.equal(body[field], 2048);
    assert.ok(!Object.hasOwn(body, enabled ? 'max_tokens' : 'max_completion_tokens'));
  }
  for (const enabled of [false, true]) {
    const {adapter, body} = await roundtrip('openai-responses', {
      supportsMaxOutputTokens:enabled, supportsStrictMode:enabled,
    });
    assert.equal(adapter.outputLimitField, enabled ? 'max_output_tokens' : null);
    assert.equal(adapter.supportsStrictTools, enabled);
    assert.equal(Object.hasOwn(body.tools[0], 'strict'), enabled);
    assert.equal(body.max_output_tokens, enabled ? 2048 : undefined);
  }
  for (const enabled of [false, true]) {
    const {adapter, body} = await roundtrip('anthropic-messages', {
      supportsTemperature:enabled, supportsEagerToolInputStreaming:enabled,
    });
    assert.equal(adapter.outputLimitField, 'max_tokens');
    assert.equal(adapter.supportsTemperature, enabled);
    assert.equal(adapter.supportsEagerToolInputStreaming, enabled);
    assert.equal(body.max_tokens, 2048);
    assert.equal(body.tools[0].eager_input_streaming ?? false, enabled);
    if (!enabled) assert.ok(!Object.hasOwn(body, 'temperature'));
  }
});
