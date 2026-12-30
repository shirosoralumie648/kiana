// Real Worker, D1, Durable Objects and R2. Only the external OAuth issuer
// and model origins are local HTTP fixtures. No Cloudflare login is needed.
import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import WebSocket from 'ws';

const cwd = fileURLToPath(new URL('..', import.meta.url));
const wrangler = join(cwd, 'node_modules', 'wrangler', 'bin', 'wrangler.js');
const host = '127.0.0.1';
const oauth = '/api/auth/github';
const originFor = server => 'http://' + host + ':' + server.address().port;

async function freePort() {
  const s = createServer();
  s.listen(0,host);
  await once(s,'listening');
  const port = s.address().port;
  await new Promise(r=>s.close(r));
  return port;
}

export async function waitFor(check, ms = 12000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    const result = await check();
    if (result) return result;
    await delay(80);
  }
  throw Error('Timed out waiting for ' + String(check).slice(0,100));
}

// For sequential exchanges, assert the next frame without scanning past errors.
export async function expectWork(socket,taskId,expected) {
  await waitFor(()=>socket.messages.length,6000);
  const frame=socket.messages.shift();
  assert.equal(frame.type,'stream_chunk');
  assert.equal(frame.taskId,taskId);
  assert.deepEqual(JSON.parse(frame.content),expected);
}

async function github(workerOrigin) {
  const flows = new Map();
  const access = new Map();
  const server = createServer(async (req,res)=>{
    const url = new URL(req.url,originFor(server));
    if (process.env.KIANA_FIXTURE_DEBUG) console.log("fixture",req.method,url.pathname);
    res.setHeader('content-type','application/json');
    const reply = data=>res.end(JSON.stringify(data));
    if (url.pathname === '/login/oauth/authorize') {
      const code = randomUUID();
      const user = Number(req.headers['x-test-identity'] ?? 42);
      const redirect = new URL(url.searchParams.get('redirect_uri'));
      const origin=workerOrigin();
      const localhostCallback=origin && redirect.origin===`http://localhost:${new URL(origin).port}`;
      if (url.searchParams.get('code_challenge_method')!=='S256' ||
          (redirect.hostname !== host && !localhostCallback) ||
          url.searchParams.get('client_id')!=='local-fixture') {
        res.writeHead(403).end(); return;
      }
      flows.set(code,{user, challenge:url.searchParams.get('code_challenge')});
      redirect.searchParams.set('code',code);
      redirect.searchParams.set('state',url.searchParams.get('state'));
      res.writeHead(302,{location: redirect.href}).end(); return;
    }
    if (url.pathname === '/login/oauth/access_token') {
      let text=''; for await (const part of req) text+=part;
      const input = JSON.parse(text);
      const grant = flows.get(input.code);
      flows.delete(input.code);
      const challenge = createHash('sha256').update(input.code_verifier).digest('base64url');
      if (grant?.challenge !== challenge || input.client_secret !== 'local-only') {
        res.writeHead(403).end(); return;
      }
      const token = randomUUID();
      access.set(token,grant.user);
      return reply({access_token:token});
    }
    if (url.pathname === '/user') {
      const token=req.headers.authorization?.split(' ')[1];
      if (!access.has(token)) { res.writeHead(401).end(); return; }
      const id=access.get(token); access.delete(token); return reply({id});
    }
    res.writeHead(404).end();
  });
  server.listen(0,host);
  await once(server,'listening');
  return server;
}

export async function startCloud(t, extraVars={},fixedPort, testScheduled=false, mapRuntimeConfig, configurePublicOrigin=false) {
  let origin;
  const issuer=await github(()=>origin);
  const state=mkdtempSync(join(tmpdir(),'kiana-worker-'));
  const config=join(cwd,'.wrangler-test-'+randomUUID()+'.toml');
  // The suite consumes the compiled build rather than recompiling on every
  // Rust edit, and cannot access a developer's bindings or account secrets.
  writeFileSync(config, readFileSync(join(cwd,'wrangler.toml'),'utf8')
    .replace(/\[build\][^\[]+/, ''));
  const legacyVars=['CLOUDFLARE_API_TOKEN','CLOUDFLARE_ACCOUNT_ID','CLOUDFLARE_API_KEY','CLOUDFLARE_EMAIL'];
  const env={...process.env,WRANGLER_SEND_METRICS:'false',CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV:'false'};
  for (const name of legacyVars) delete env[name];
  let proc;
  let log='';
  t.after(async ()=>{
    if (proc && proc.exitCode === null && proc.signalCode === null) {
      const done=once(proc,'exit');
      proc.kill('SIGTERM');
      await Promise.race([done,delay(3000,null,{ref:false})]);
      if (proc.exitCode===null && proc.signalCode===null) proc.kill('SIGKILL');
    }
    issuer.closeAllConnections();
    issuer.close();
    rmSync(config,{force:true}); rmSync(state,{recursive:true,force:true});
  });
  const common=['--local','--persist-to',state,'--config',config];
  execFileSync(process.execPath,[wrangler,'d1','migrations','apply','DB',...common],
    {cwd,env,stdio:['ignore','pipe','pipe'],timeout:90000});
  if (mapRuntimeConfig) writeFileSync(config, mapRuntimeConfig(readFileSync(config, 'utf8')));
  const vars={LOCAL_GITHUB_ORIGIN:originFor(issuer), ...extraVars};
  // Wrangler cannot inherit the listener. Minimize the release/bind gap and
  // retry only a confirmed bind collision, with the same migrated test DB.
  for (let attempt=1; ; attempt++) {
    const port=fixedPort??await freePort();
    origin='http://'+host+':'+port;
    log='';
    const args=[wrangler,'dev',...common,'--ip',host,'--port',String(port),
      '--inspector-port','0','--show-interactive-dev-session=false',
      ...(testScheduled?['--test-scheduled']:[]),
      ...Object.entries(configurePublicOrigin ? {PUBLIC_ORIGIN:origin,...vars} : vars)
        .flatMap(([k,v])=>['--var',k+':'+v])];
    const child=proc=spawn(process.execPath,args,{cwd,env,stdio:['ignore','pipe','pipe']});
    for(const pipe of [child.stdout,child.stderr])pipe.on('data',chunk=>{
      if (child===proc) log=(log+chunk.toString()).slice(-32768);
    });
    try {
      await waitFor(async()=>{
        if(child.exitCode!==null||child.signalCode!==null)throw Error('wrangler exited ('+child.exitCode+')');
        try {
          const r=await fetch(origin+'/api/health');
          return r.ok && (await r.json()).ok;
        }catch{return false;}
      },60000);
      break;
    } catch (e) {
      if(fixedPort||attempt>=4||child.exitCode===null||!/address already in use|EADDRINUSE/i.test(log))
        throw Error(e.message+' '+log.slice(-950));
    }
  }
  const send=(path,{cookie,token,data,headers={},method,...rest}={})=>fetch(origin+path,{
    method:method || (data===undefined?'GET':'POST'), redirect:'manual',
    headers:{...(data!==undefined?{'content-type':'application/json'}:{}),
      ...(cookie?{cookie,origin}:{}),...(token?{authorization:'Bearer '+token}:{}),...headers},
    body:data===undefined?undefined:JSON.stringify(data),...rest,
  });
  const browser=async (user=42, back)=>{
    const start=await send(back === undefined ? oauth : oauth + "?return=" + encodeURIComponent(back));
    assert.equal(start.status,303);
    const state=start.headers.getSetCookie()[0].split(';')[0];
    const challenge=await fetch(start.headers.get('location'),{redirect:'manual',headers:{'x-test-identity':String(user)}});
    assert.equal(challenge.status,302);
    const callback=challenge.headers.get('location');
    const finish=await fetch(callback,{headers:{cookie:state},redirect:'manual'});
    assert.equal(finish.status,303,'OAuth callback: '+(await finish.text()).slice(0,120));
    const cookie=finish.headers.getSetCookie().find(v=>v.startsWith('kiana_session='));
    assert.match(cookie,/HttpOnly/);
    assert.match(cookie,/SameSite=Lax/);
    return {cookie:cookie.split(';')[0],callback,state,location:finish.headers.get('location')};
  };
  const approve=async(cookie,user_code,approved=true)=>{
    const inspect=await send('/api/auth/device/inspect',{cookie,data:{user_code}});
    assert.equal(inspect.status,200);
    const spec=await inspect.json();
    const decide=await send('/api/auth/device/decision',{cookie,data:{user_code,id:spec.id,approve:approved}});
    assert.equal(decide.status,200);
    return spec;
  };
  const enroll=async (cookie,name)=>{
    const start=await send('/api/auth/device/start',{data:{name,os:'linux',persistent:true}});
    assert.equal(start.status,200);
    const challenge=await start.json();
    const spec=await approve(cookie,challenge.user_code);
    assert.equal(spec.name,name);
    const claim=await send('/api/auth/device/poll',{data:{device_code:challenge.device_code}});
    assert.equal(claim.status,200);
    const result=await claim.json();
    assert.equal(result.session_id,spec.id);
    return {id:result.session_id,token:result.access_token,account:result.account_id,challenge};
  };
  const connect=async device=>{
    const ws=new WebSocket(origin.replace('http:','ws:')+'/api/mesh/relay',
        {headers:{authorization:'Bearer '+device.token},handshakeTimeout:5000});
    t.after(()=>ws.terminate());
    const messages=[];
    ws.on('message',raw=>messages.push(JSON.parse(raw.toString())));
    const closed=new Promise(resolve=>ws.once('close',code=>resolve(code)));
    await once(ws,'open');
    const read=type=>waitFor(()=> {
      const index=messages.findIndex(m=>m.type===type);
      return index<0?undefined:messages.splice(index,1)[0];
    },6000);
    const hello=await read('device_hello');
    assert.equal(hello.deviceId,device.id);
    return {read,messages,ws,closed,send:msg=>ws.send(JSON.stringify(msg))};
  };
  const d1=sql=>execFileSync(process.execPath,[wrangler,'d1','execute','DB',...common,'--command',sql],
    {cwd,env,stdio:['ignore','pipe','pipe'],timeout:30000});
  return {origin,send,browser,approve,enroll,connect,d1,log:()=>log,state,config};
}
