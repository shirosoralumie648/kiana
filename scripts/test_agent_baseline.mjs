// Standalone Agent. Real CLI, temporary profile and project, deterministic replies.
// Check what the provider can actually see and what changes on disk.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { promisify } from 'node:util';
import { fixture, textContent } from './personal_desk_fixture.mjs';

const names = request => request.tools?.map(t => t.function.name) ?? [];
const toolResult = request => request.messages.find(m=>m.role==='tool')?.content;
const exec = promisify(execFile);

async function agent(t, reply) {
  const setup = await fixture(t, reply);
  const {binary,cwd,env,requests} = setup;
  async function ask(question,...flags) {
    const first = requests.length;
    const call = exec(binary,['--offline','--app','agent','--max-turns','3',...flags,'-p',question],
      {cwd,env,timeout:45000});
    call.child.stdin.end();
    const {stdout} = await call;
    return {stdout,turns:requests.slice(first)};
  }
  return {...setup,ask};
}

test('Agent resumes the selected session, forks history and keeps PM and new conversations separate',
  {timeout:150000}, async t => {
    const {ask,requests,cli} = await agent(t, ()=>'AGENT_REPLY');
    const session = 'a85e9729-1fe8-4c74-a48f-718bae6a42be';
    const saved = await ask('INITIAL_MARKER','--session-id',session,'--output-format','json');
    const result = JSON.parse(saved.stdout);
    assert.equal(result.type,'result');
    assert.equal(result.is_error,false);
    assert.equal(result.result,'AGENT_REPLY');
    const fork = await ask('ONLY_ON_BRANCH','--fork',session,'--output-format','stream-json');
    const events = fork.stdout.trim().split('\n').map(line=>JSON.parse(line));
    assert.equal(events.at(-1).type,'result');
    assert.equal(events.at(-1).result,'AGENT_REPLY');
    assert.match(textContent(fork.turns[0]),/INITIAL_MARKER/);
    const resumed = await ask('BACK_TO_ORIGINAL','--session-id',session);
    assert.match(textContent(resumed.turns[0]),/INITIAL_MARKER/);
    assert.doesNotMatch(textContent(resumed.turns[0]),/ONLY_ON_BRANCH/);
    const isolated = await ask('START_NEW','--no-session');
    assert.doesNotMatch(textContent(isolated.turns[0]),/INITIAL_MARKER|ONLY_ON_BRANCH|BACK_TO_ORIGINAL/);
    await cli('-p','What is your role?');
    assert.match(textContent(requests.at(-1)),/Personal PM Home/);
    assert.doesNotMatch(textContent(requests.at(-1)),/INITIAL_MARKER|ONLY_ON_BRANCH|BACK_TO_ORIGINAL|START_NEW/);
    assert.equal(requests.length,5);
  });

test('Project skills require trust, and load the body only after an Agent asks for it',
  {timeout:120000}, async t => {
    const {cwd,ask,initProject} = await agent(t, input=>{
      if (textContent(input).includes('USE_THE_SKILL') && !toolResult(input)) {
        return {name:'skill',args:{name:'check-album'}};
      }
      return 'DONE';
    });
    await initProject();
    const dir = join(cwd,'.kiana','skills','check-album');
    await mkdir(dir,{recursive:true});
    await writeFile(join(dir,'SKILL.md'),[
      '---','name: check-album','description: ALBUM_SKILL_INDEX','---','ALBUM_SKILL_BODY','',
    ].join('\n'));
    for (const flags of [['--no-trust-project'],['--trust-project','--no-skills']]) {
      const {turns} = await ask('DISCOVER','--no-session',...flags);
      assert.equal(turns.length,1);
      assert.doesNotMatch(textContent(turns[0]),/ALBUM_SKILL_(INDEX|BODY)/);
    }
    const invoke = (...flags) => ask('USE_THE_SKILL','--no-session','--trust-project',...flags);
    const blocked = await invoke();
    assert.equal(blocked.turns.length,2);
    assert.ok(names(blocked.turns[0]).includes('skill'));
    assert.match(textContent(blocked.turns[0]),/ALBUM_SKILL_INDEX/);
    assert.match(toolResult(blocked.turns[1]),/This run is non-interactive: no one can approve this action/);
    assert.match(toolResult(blocked.turns[1]),/--allow "tool:skill"/);
    assert.doesNotMatch(textContent(blocked.turns[1]),/ALBUM_SKILL_BODY/);
    const {turns} = await invoke('--allow','tool:skill');
    assert.equal(turns.length,2);
    assert.ok(names(turns[0]).includes('skill'));
    assert.match(textContent(turns[0]),/ALBUM_SKILL_INDEX/);
    assert.doesNotMatch(textContent(turns[0]),/ALBUM_SKILL_BODY/);
    assert.match(toolResult(turns[1]),/ALBUM_SKILL_BODY/);
  });

test('A user PreToolUse hook can stop an allowed read before file content reaches the provider',
  {timeout:120000,skip:process.platform==='win32'}, async t => {
    const {cwd,env,ask} = await agent(t,input=>input.messages.some(m=>m.role==='tool')?
      'DONE':{name:'read',args:{path:'album.txt'}});
    await writeFile(join(cwd,'album.txt'),'READ_MARKER');
    const read = () => ask('READ_ALBUM','--tools','read','--no-session');
    const ordinary = await read();
    assert.match(toolResult(ordinary.turns.at(-1)),/READ_MARKER/);
    const path = join(env.KIANA_CODING_AGENT_DIR,'settings.json');
    const settings = JSON.parse(await readFile(path,'utf8'));
    settings.hooks = {PreToolUse:[{matcher:'read',hooks:[
      {type:'command',command:'echo BLOCKED_BY_LOCAL_HOOK >&2; exit 2',timeout:5},
    ]}]};
    await writeFile(path,JSON.stringify(settings));
    const {turns} = await read();
    assert.equal(turns.length,2);
    assert.ok(names(turns[0]).includes('read'));
    assert.match(toolResult(turns[1]),/BLOCKED_BY_LOCAL_HOOK/);
    assert.doesNotMatch(textContent(turns[1]),/READ_MARKER/);
  });

test('Agent calls an enabled stdio MCP tool, while --no-mcp and the Personal PM omit it',
  {timeout:120000}, async t => {
    const tool = 'mcp__fixture__decide';
    const {env,cli,requests,ask} = await agent(t,query=>{
      if (textContent(query).includes('TEST_STDIO_CALL') && !query.messages.some(m=>m.role==='tool')) {
        return {name:tool,args:{tool_name:'read',input:{path:'album.txt'}}};
      }
      return 'DONE';
    });
    const script = join(import.meta.dirname,'../crates/kiana-coding-agent/tests/fixtures/mcp-permission-server.mjs');
    const server = {command:process.execPath,args:[script],exposure:'direct'};
    await writeFile(join(env.KIANA_CODING_AGENT_DIR,'mcp.json'),JSON.stringify({mcpServers:{fixture:server}}));
    const canSee = request => names(request).includes(tool);
    const enabled = await ask('TEST_STDIO_CALL','--no-session','--allow','tool:' + tool);
    assert.equal(canSee(enabled.turns[0]),true);
    assert.equal(enabled.turns.length,2);
    assert.match(toolResult(enabled.turns[1]),/updatedInput/);
    assert.match(toolResult(enabled.turns[1]),/album\.txt/);
    const disabled = await ask('INSPECT_TOOLS','--no-session','--no-mcp');
    assert.equal(canSee(disabled.turns[0]),false);
    await cli('-p','INSPECT_TOOLS');
    assert.match(textContent(requests.at(-1)),/Personal PM Home/);
    assert.equal(canSee(requests.at(-1)),false);
    assert.equal(requests.length,4);
  });

test('An existing file needs a prior read and permission before an Agent can replace it',
  {timeout:90000}, async t => {
    const {cwd,ask} = await agent(t,input=>{
      const calls = input.messages.filter(m=>m.role==='tool');
      const readFirst = textContent(input).includes('READ_FIRST');
      if (readFirst && !calls.length) return {name:'read',args:{path:'sample.txt'}};
      if (calls.length===Number(readFirst)) return {name:'write',args:{path:'sample.txt',content:'EDITED'}};
      return 'DONE';
    });
    const file = join(cwd,'sample.txt');
    await writeFile(file,'ORIGINAL');
    const attempt = await ask('WRITE_DIRECTLY','--no-session','--tools','read,write','--permission-mode','workspace');
    assert.match(toolResult(attempt.turns[1]),/ReadBeforeEdit/);
    assert.equal(await readFile(file,'utf8'),'ORIGINAL');
    for (const mode of ['workspace','read-only']) {
      await writeFile(file,'ORIGINAL');
      const {turns} = await ask('READ_FIRST','--no-session','--tools','read,write','--permission-mode',mode);
      assert.match(toolResult(turns[1]),/ORIGINAL/);
      assert.equal(turns.length,3);
      assert.equal(await readFile(file,'utf8'),mode==='workspace'?'EDITED':'ORIGINAL',
        JSON.stringify(turns[2].messages.at(-1)));
    }
  });
