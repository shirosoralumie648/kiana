// RFC 8292 restricted subscription authentication. No message content,
// tool arguments, session cookies or account identifiers leave the Worker.
const bytes = new TextEncoder();
function encode(input) {
  return btoa(String.fromCharCode(...new Uint8Array(input)))
    .replaceAll('+','-').replaceAll('/','_').replaceAll('=','');
}

export async function wake(endpoint, privateJwk, publicKey, subject) {
  const key = await crypto.subtle.importKey('jwk', JSON.parse(privateJwk),
    {name:'ECDSA',namedCurve:'P-256'},false,['sign']);
  const claims = {aud:new URL(endpoint).origin, sub:subject, exp:Math.floor(Date.now()/1000)+1800};
  const jwt = encode(bytes.encode('{"typ":"JWT","alg":"ES256"}'))+'.'+encode(bytes.encode(JSON.stringify(claims)));
  const signature = await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},key,bytes.encode(jwt));
  const token = jwt+'.'+encode(signature);
  const reply = await fetch(endpoint,{method:'POST',redirect:'manual',signal:AbortSignal.timeout(6000),
    headers:{TTL:'120',Authorization:'vapid t='+token+', k='+publicKey},body:new Uint8Array(0)});
  await reply.body?.cancel();
  return reply.status;
}
