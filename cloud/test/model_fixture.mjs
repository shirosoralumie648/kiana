import {once} from 'node:events';
import {createServer} from 'node:http';
import {startCloud} from './fixture.mjs';

const chat='/v1/chat/completions', messages='/v1/messages';

export async function setup(t,limit=5,extras={},beforePlan) {
  const {MODEL_FIXTURE_COST,...cloudExtras}=extras;
  const calls=[],tools=[];
  const upstream=createServer(async(req,res)=>{
    const chunks=[];
    for await(const part of req)chunks.push(part);
    const body=JSON.parse(Buffer.concat(chunks));
    calls.push({headers:req.headers,url:req.url,body});
    const text=JSON.stringify([body.messages,body.system,body.instructions,body.systemInstruction,body.input,body.contents]);
    const stream=body.stream||req.url.endsWith(':streamGenerateContent?alt=sse');
    if(text.includes('FAIL_KEY')){
      res.writeHead(401,{'content-type':'application/json'});
      return res.end('{"error":"operator-key-do-not-copy"}');
    }
    if(text.includes('RETRY_HINT_FIXTURE:') || text.includes('RETRY_503_FIXTURE:')) {
      const is503=text.includes('RETRY_503_FIXTURE:');
      const hint=body.messages[0].content.split(is503?'RETRY_503_FIXTURE:':'RETRY_HINT_FIXTURE:')[1];
      const headers={'content-type':'application/json','x-upstream-secret':'do-not-forward'};
      if(hint!=='missing')headers['retry-after']=hint;
      res.writeHead(is503?503:429,headers);
      return res.end('{"error":"private upstream detail"}');
    }
    if(text.includes('RATE_LIMIT_FIXTURE') || text.includes('UPSTREAM_ERROR_FIXTURE')) {
      const status=text.includes('RATE_LIMIT_FIXTURE')?429:500;
      res.writeHead(status,{'content-type':'application/json'});
      return res.end('{"error":"fixture diagnostic excluded from log"}');
    }
    if(text.includes('MISSING_USAGE_FIXTURE')) {
      res.writeHead(200,{'content-type':'application/json'});
      return res.end('{"choices":[{"message":{"role":"assistant","content":"fixture reply excluded from log"}}]}');
    }
    if(text.includes('SLOW_FIRST_FIXTURE') || text.includes('INTERRUPTED_STREAM_FIXTURE')) {
      res.writeHead(200,{'content-type':'text/event-stream'});
      res.flushHeaders();
      const delay=setTimeout(()=>{
        res.write('data: {"choices":[{"delta":{"content":"fixture reply excluded from log"}}]}\n\n');
        if(text.includes('INTERRUPTED_STREAM_FIXTURE')) {
          const interrupted=setTimeout(()=>res.destroy(),80);
          res.on('close',()=>clearTimeout(interrupted));
        } else {
          res.end('data: {"usage":{"prompt_tokens":11,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":4},"completion_tokens_details":{"reasoning_tokens":2}}}\n\ndata: [DONE]\n\n');
        }
      },140);
      res.on('close',()=>clearTimeout(delay));
      return;
    }
    if(text.includes('CACHE_CREATION_FIXTURE') && req.url===messages && !stream) {
      res.writeHead(200,{'content-type':'application/json'});
      return res.end(JSON.stringify({content:[{type:'text',text:'cache fixture reply'}],
        usage:{input_tokens:7,output_tokens:3,cache_creation_input_tokens:5,
          cache_creation:{ephemeral_5m_input_tokens:2,ephemeral_1h_input_tokens:3}}}));
    }
    if(text.includes('REDIRECT_KEY')){
      res.writeHead(307,{location:chat});
      return res.end();
    }
    res.writeHead(200,{'content-type':stream?'text/event-stream':'application/json',
      'set-cookie':'upstream-secret=true','x-proxy-key':'operator-key-do-not-copy'});
    const event=(item,type='')=>res.write((type?'event: '+type+'\n':'')+'data: '+JSON.stringify(item)+'\n\n');
    if(!stream&&text.includes('PROTOCOL_PLAN_FIXTURE')){
      const reply=JSON.stringify({type:'reply',text:'PORTABLE_PLANNING_REPLY'});
      if(req.url===messages)return res.end(JSON.stringify({content:[{type:'text',text:reply}],usage:{input_tokens:7,output_tokens:3}}));
      if(req.url==='/v1/responses')return res.end(JSON.stringify({output:[{type:'message',content:[{type:'output_text',text:reply}]}],usage:{input_tokens:7,output_tokens:3}}));
      if(req.url.startsWith('/v1beta/models/actual-gemini:'))return res.end(JSON.stringify({candidates:[{content:{parts:[{text:reply}]}}],usageMetadata:{promptTokenCount:7,candidatesTokenCount:3}}));
      return res.end(JSON.stringify({choices:[{message:{content:reply}}],usage:{prompt_tokens:7,completion_tokens:3}}));
    }
    if(req.url==='/v1/responses')return responses(res,body,event);
    if(req.url.startsWith('/v1beta/models/actual-gemini:'))return gemini(res,stream,event);
    const usage={prompt_tokens:17, completion_tokens:4, total_tokens:21};
    if(!body.stream){
      if(text.includes("personal PM")){
        const {message:query,projects}=JSON.parse(body.messages.at(-1).content);
        if(beforePlan)await beforePlan(query);
        const target=alias=>projects.find(p=>p.project===alias)?.device;
        const task=(project,access,objective,device=target(project))=>({
          project,access,objective,device,network:false,acceptanceCriteria:["file:README.md exists"],
          reason:"项目登记与任务相符",
        });
        const plan=query==="检查 gallery 的 README，再跑一下 billing 的测试"
          ? {type:"plan",tasks:[task("gallery","read","检查 gallery 的 README"),task("billing","execute","跑一下 billing 的测试")]}
          :query==="错配设备" ? {type:"plan",tasks:[task("gallery","read","查看说明",target("billing"))]}
          :query==="看看相册" ? {type:"plan",tasks:[task("gallery","read","查看说明")]}
          :query.includes("PM_PLAN") ? {type:"dispatch",acceptanceCriteria:["file:README.md exists"]}
          :query.includes("PM_INVALID") ? {type:"reply",text:"invalid",device:"Builder"}
          :{type:"reply",text:"PM_TEST_RESPONSE"};
        return res.end(JSON.stringify({choices:[{message:{role:"assistant",content:JSON.stringify(plan)}}],usage}));
      }
      if(req.url===messages)return res.end(JSON.stringify({
        content:[{type:'text',text:'hello'}],usage:{input_tokens:7,output_tokens:3}}));
      return res.end(JSON.stringify({choices:[{message:{role:'assistant',content:'hello'}}],usage}));
    }
    if(req.url===messages){
      const emit=(type,rest)=>event({type,...rest},type);
      emit('message_start',{message:{id:'msg_1',model:body.model,type:'message',role:'assistant',
        content:[],usage:{input_tokens:7,output_tokens:0}}});
      emit('content_block_start',{index:0,content_block:{type:'text',text:''}});
      emit('content_block_delta',{index:0,delta:{type:'text_delta',text:'Kiana 消息成功'}});
      emit('content_block_stop',{index:0});
      emit('message_delta',{delta:{stop_reason:'end_turn',stop_sequence:null},usage:{output_tokens:3}});
      emit('message_stop',{});
      return res.end();
    }
    const common={id:'chatcmpl-1',created:1700000000,model:body.model,object:'chat.completion.chunk'};
    if(tools.length){
      const {id,name,args}=tools.shift();
      const call={index:0,type:'function',id,function:{name,arguments:JSON.stringify(args)}};
      event({...common,choices:[{index:0,delta:{role:'assistant',tool_calls:[call]},finish_reason:'tool_calls'}]});
      event({...common,choices:[],usage});
      return res.end('data: [DONE]\n\n');
    }
    event({...common,choices:[{index:0,delta:{role:'assistant',content:text.includes('NEW_TURN_FROM_B')?'已跨设备续接':'Kiana 对话成功'},finish_reason:null}]});
    event({...common,choices:[{index:0,delta:{},finish_reason:'stop'}]});
    event({...common,choices:[],usage});
    res.end('data: [DONE]\n\n');
  });
  upstream.listen(0,'127.0.0.1');
  await once(upstream,'listening');
  t.after(()=>{upstream.closeAllConnections();upstream.close();});
  const origin='http://127.0.0.1:'+upstream.address().port;
  const common={contextWindow:98304,maxTokens:4096,secret:'MODEL_KEY_TEST',structuredOutput:true,
    cost:MODEL_FIXTURE_COST??{input:1.2,output:3.5}};
  const models=[{...common,id:'sky-chat',name:'Sky Chat',api:'openai-completions',endpoint:origin+chat,
    thinkingLevelMap:{off:null,low:'low',medium:'medium',high:'high'}},
    {...common,id:'sky-msg',name:'Sky Messages',api:'anthropic-messages',endpoint:origin+messages},
    {...common,id:'sky-responses',name:'Sky Responses',api:'openai-responses',endpoint:origin+'/v1/responses'},
    {...common,id:'sky-gemini',name:'Sky Gemini',api:'google-generative-ai',
      endpoint:origin+'/v1beta/models/actual-gemini:generateContent'}];
  // Planner resolution needs the explicit trusted origin. Push fixture tests
  // intentionally leave it unset to exercise their local-only HTTP endpoint.
  const f=await startCloud(t,{MODEL_KEY_TEST:'operator-key-do-not-copy',
     MODEL_REQUESTS_PER_DAY:String(limit), MODEL_CATALOG:JSON.stringify(models), ...cloudExtras},
     undefined, false, undefined, !cloudExtras.LOCAL_PUSH_ORIGIN);
  return {...f,calls,tools,upstream:origin};
}

// Actual provider wire shapes. Keep the endpoint model different from the
// published Gemini alias to catch accidental interpolation of a client ID.
function responses(res,body,event) {
  const text='Kiana Responses 成功';
  const part={type:'output_text',text,annotations:[]};
  const item={type:'message',role:'assistant',id:'msg_fixture',content:[part],status:'completed'};
  const usage={input_tokens:11,output_tokens:5,total_tokens:16,output_tokens_details:{reasoning_tokens:1}};
  const response={id:'resp_fixture',object:'response',model:body.model,created_at:1700000000,
    status:'completed',output:[item],usage};
  if(!body.stream)return res.end(JSON.stringify(response));
  let sequence=0;
  const emit=(type,extra)=>event({type,sequence_number:sequence++,...extra},type);
  emit('response.created',{response:{...response,output:[],status:'in_progress',usage:null}});
  emit('response.output_item.added',{output_index:0,item:{...item,content:[],status:'in_progress'}});
  const place={item_id:item.id,output_index:0,content_index:0};
  emit('response.content_part.added',{...place,part:{...part,text:''}});
  emit('response.output_text.delta',{...place,delta:text});
  emit('response.output_text.done',{...place,text});
  emit('response.content_part.done',{...place,part});
  emit('response.output_item.done',{output_index:0,item});
  emit('response.completed',{response});
  return res.end();
}

function gemini(res,stream,event) {
  const reply={candidates:[{index:0,content:{role:'model',parts:[{text:'Kiana Gemini 成功'}]},finishReason:'STOP'}],
    usageMetadata:{promptTokenCount:9,candidatesTokenCount:3,thoughtsTokenCount:2,totalTokenCount:14}};
  if(!stream)return res.end(JSON.stringify(reply));
  event(reply);
  return res.end();
}
