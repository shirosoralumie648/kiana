// Drive a real CLI with a disposable home. Neither a developer's cloud
// token nor their project trust settings are ever read by this harness.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
import { waitFor } from './fixture.mjs';

export function terminal(t,origin,name) {
  const home=mkdtempSync(join(tmpdir(),'kiana-device-'));
  const dir=join(home,'agent');
  const cwd=join(home,'project');
  mkdirSync(cwd);
  t.after(()=>rmSync(home,{recursive:true,force:true}));
  const env = { HOME:home,USERPROFILE:home,XDG_CONFIG_HOME:home,XDG_CACHE_HOME:home,
    PATH:process.env.PATH,LANG:'C.UTF-8',KIANA_TELEMETRY:'0', KIANA_CODING_AGENT_DIR:dir, KIANA_API_BASE_URL:origin };
  const run=(args,overrides={})=>{
    const child=spawn(process.env.KIANA_TEST_BIN,args,{cwd,env:{...env,...overrides},
      stdio:['pipe','pipe','pipe']});
    const proc={child,out:'',err:''};
    child.stdout.on('data',b=>{proc.out+=b.toString();});
    child.stderr.on('data',b=>{proc.err+=b.toString();});
    proc.done=once(child,'close').then(([code])=>code);
    t.after(()=>{if (child.exitCode===null)child.kill('SIGKILL');});
    return proc;
  };
  const call=async (args,overrides)=>{
    const proc=run(args,overrides);
    proc.child.stdin.end();
    await waitFor(()=>proc.child.exitCode!==null,30000);
    assert.equal(await proc.done,0,[args[0],proc.err.slice(0,160)].join(' '));
    return proc.out;
  };
  const login=async (cloud,owner,plain=false)=>{
    const proc=run(plain?['login']:['login','--device-code','--name',name]);
    const code=await waitFor(()=>{
      if(proc.child.exitCode!==null)throw Error('Login exited: '+proc.err.slice(0,120));
      return proc.out.match(/KIAN-[0-9]{6}/)?.[0];
    });
    assert.equal((await cloud.approve(owner.cookie,code)).name,name);
    await waitFor(()=>proc.child.exitCode!==null,10000);
    assert.equal(await proc.done,0,proc.err.slice(0,160));
    const session=JSON.parse(readFileSync(join(dir,'device-session.json'),'utf8'));
    assert.equal((proc.out+proc.err).includes(session.token),false);
    return {id:session.deviceId,token:session.token,account:session.accountId};
  };
  return {home,dir,cwd,env,run,call,login};
}
