// A deliberately capability-free, read-only preview of console assets.
export default {
  async fetch(req, env) {
    const {pathname} = new URL(req.url);
    const reply = (data, status=200) => Response.json(data, {
      status, headers:{'cache-control':'no-store','x-kiana-preview':'synthetic'},
    });
    if (req.method === 'GET' && pathname === '/api/auth/status') {
      const loggedIn = req.headers.get('cookie')?.split(';').some(item => item.trim() === 'kiana_preview=1');
      return loggedIn ? reply({accountId:'preview',deviceId:null,expiresAt:Date.now()+3600_000}) : reply({error:'login_required'},401);
    }
    if (req.method === 'GET' && pathname === '/api/auth/github') {
      return new Response(null, {status:303,headers:{
        location:'/overview','set-cookie':'kiana_preview=1; Path=/; HttpOnly; SameSite=Lax; Secure; Max-Age=3600',
      }});
    }
    if (pathname === '/api/auth/logout' && req.method === 'POST') {
      return new Response(null,{status:204,headers:{'set-cookie':'kiana_preview=; Path=/; Secure; Max-Age=0'}});
    }
    if (pathname === '/v1/chat/completions' && req.method === 'POST') {
      return reply({object:'chat.completion',model:'fake',choices:[
        {index:0,message:{role:'assistant',content:'Preview fixture response'},finish_reason:'stop'},
      ]});
    }
    if (pathname.startsWith('/api/') || pathname.startsWith('/v1/')) {
      return reply({error:'fixture_unavailable'},404);
    }
    return env.ASSETS.fetch(req);
  },
};
