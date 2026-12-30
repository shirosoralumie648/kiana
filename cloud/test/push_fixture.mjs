// Local standards boundary. Check the actual Worker POST and verify its
// VAPID signature before delivering a push event to the browser harness.
import {once} from 'node:events';
import {createServer} from 'node:http';
import {webcrypto} from 'node:crypto';
import assert from 'node:assert/strict';
import {startCloud} from './fixture.mjs';

export async function pushFixture(t, modelSetup){
  const {subtle}=webcrypto;
  const key=await subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const publicKey=Buffer.from(await subtle.exportKey('raw',key.publicKey)).toString('base64url');
  const secret=JSON.stringify(await subtle.exportKey('jwk',key.privateKey));
  const subject='mailto:test@example.org';
  const messages=[],errors=[];
  const bridge={status:201};
  const mock=createServer(async(req,res)=>{
    try{
      assert.equal(req.method,'POST');
      let size=0;for await(const chunk of req)size+=chunk.length;
      assert.equal(size,0);
      assert.equal(req.headers.cookie,undefined);
      assert.equal(req.headers.ttl,'120');
      const parts=req.headers.authorization.match(/^vapid t=(\S+), k=(\S+)$/);
      assert.equal(parts[2],publicKey);
      const [head,body,signature]=parts[1].split('.');
      const claims=JSON.parse(Buffer.from(body,'base64url'));
      assert.equal(claims.aud,origin);
      assert.equal(claims.sub,subject);
      assert.ok(claims.exp>Date.now()/1000 && claims.exp<Date.now()/1000+3600);
      assert.ok(await subtle.verify({name:'ECDSA',hash:'SHA-256'},key.publicKey,
        Buffer.from(signature,'base64url'),Buffer.from(head+'.'+body)));
      messages.push(req.url);
      const status=bridge.statusByPath?.[req.url]??bridge.status;
      const delay=bridge.delayByPath?.[req.url]??0;
      if(delay)await new Promise(resolve=>setTimeout(resolve,delay));
      if(status===201)await bridge.deliver?.();
      res.writeHead(status).end();
    }catch(e){errors.push(e.message);res.writeHead(400).end();}
  });
  mock.listen(0,'127.0.0.1');
  await once(mock,'listening');
  const origin='http://127.0.0.1:'+mock.address().port;
  t.after(()=>{mock.closeAllConnections();mock.close();assert.deepEqual(errors,[]);});
  const variables={LOCAL_PUSH_ORIGIN:origin,PM_VAPID_JWK:secret,PM_VAPID_SUBJECT:subject};
  const server=await (modelSetup ? modelSetup(variables) : startCloud(t,variables));
  return {...server,bridge,messages,errors,publicKey,endpoint:origin+'/device-phone'};
}
