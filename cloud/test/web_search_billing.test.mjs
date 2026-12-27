import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {setTimeout as delay} from 'node:timers/promises';
import {test} from 'node:test';
import {startCloud, waitFor} from './fixture.mjs';

const MARKER='RESULT_MARKER_7d2a';
const SECRET='SECRET_QUERY_TOKEN';
const SEARCH_URL='https://search.example/';
const APIS={chat:'openai-completions',messages:'anthropic-messages',responses:'openai-responses',gemini:'google-generative-ai'};
const PROTOCOLS=[
  {key:'chat',model:'sky-chat'},
  {key:'messages',model:'sky-msg'},
  {key:'responses',model:'sky-responses'},
  {key:'gemini',model:'sky-gemini'},
];
const SAMPLES=[
  {marker:'WS_NO_SEARCH',uses:0},
  {marker:'WS_ONE_SEARCH',uses:1},
  {marker:'WS_THREE_SEARCH',uses:3},
  {marker:'WS_FAIL_SEARCH',uses:0},
];

function sampleFor(text) {
  return {
    uses:text.includes('WS_THREE_SEARCH')?3:(text.includes('WS_ONE_SEARCH')||text.includes('WS_PAUSE_TURN'))?1:0,
    fail:text.includes('WS_FAIL_SEARCH'),
    pause:text.includes('WS_PAUSE_TURN'),
  };
}

function chatReply(res,body,stream,event,{uses,fail}) {
  const text=fail?'搜索失败：'+MARKER:MARKER+' 回答';
  const annotations=[];
  for(let i=0;i<uses;i++)annotations.push({
    type:'url_citation',
    url_citation:{url:SEARCH_URL+(i+1),title:'Example '+(i+1),start_index:i*10,end_index:i*10+5},
  });
  if(uses>0)annotations.push(structuredClone(annotations[0]));
  const message={role:'assistant',content:text,...(annotations.length?{annotations}:{})};
  const usage={prompt_tokens:1000,completion_tokens:1000,total_tokens:2000};
  if(!stream)return res.end(JSON.stringify({
    id:'chatcmpl_ws',object:'chat.completion',created:1700000000,model:body.model,
    choices:[{index:0,message,finish_reason:'stop'}],usage,
  }));
  const common={id:'chatcmpl_ws',created:1700000000,model:body.model,object:'chat.completion.chunk'};
  event({...common,choices:[{index:0,delta:{role:'assistant',content:text},finish_reason:null}]});
  if(annotations.length)event({...common,choices:[{index:0,delta:{annotations},finish_reason:null}]});
  event({...common,choices:[{index:0,delta:{},finish_reason:'stop'}]});
  event({...common,choices:[],usage});
  res.end('data: [DONE]\n\n');
}

function messagesContent(uses,fail) {
  const content=[];
  for(let i=0;i<uses;i++){
    const id='srvtoolu_'+(i+1);
    content.push({type:'server_tool_use',id,name:'web_search',input:{query:`${SECRET}_${i+1}`}});
    content.push({
      type:'web_search_tool_result',tool_use_id:id,
      content:[{type:'web_search_result',url:SEARCH_URL+(i+1),title:'Example '+(i+1),encrypted_content:'ENCRYPTED_RESULT_'+(i+1)}],
    });
    if(i===0)content.push(structuredClone(content[content.length-1]));
  }
  if(fail){
    content.push({type:'server_tool_use',id:'srvtoolu_fail',name:'web_search',input:{query:`${SECRET}_fail`}});
    content.push({
      type:'web_search_tool_result',tool_use_id:'srvtoolu_fail',
      content:{type:'web_search_tool_result_error',error_code:'max_uses_exceeded'},
    });
  }
  const text=fail?'搜索失败：'+MARKER:MARKER+' 回答';
  const block={type:'text',text};
  if(uses>0)block.citations=[{
    type:'web_search_result_location',url:SEARCH_URL+'1',title:'Example 1',cited_text:MARKER,encrypted_index:'ENC_INDEX',
  }];
  content.push(block);
  return content;
}

function messagesReply(res,body,stream,event,{uses,fail,pause}) {
  const content=messagesContent(uses,fail);
  const stop=pause?'pause_turn':'end_turn';
  if(!stream){
    const usage={input_tokens:1000,output_tokens:1000};
    if(!fail)usage.server_tool_use={web_search_requests:uses};
    return res.end(JSON.stringify({
      id:'msg_ws',type:'message',role:'assistant',model:body.model,
      content,stop_reason:stop,stop_sequence:null,usage,
    }));
  }
  const emit=(type,rest)=>event({type,...rest},type);
  emit('message_start',{message:{id:'msg_ws',type:'message',role:'assistant',model:body.model,content:[],
    usage:{input_tokens:1000,output_tokens:0}}});
  let index=0;
  for(const block of content){
    if(block.type==='server_tool_use'){
      emit('content_block_start',{index,content_block:{type:'server_tool_use',id:block.id,name:'web_search',input:{}}});
      emit('content_block_delta',{index,delta:{type:'input_json_delta',partial_json:JSON.stringify(block.input)}});
      emit('content_block_stop',{index});
    }else if(block.type==='web_search_tool_result'){
      emit('content_block_start',{index,content_block:block});
      emit('content_block_stop',{index});
    }else{
      emit('content_block_start',{index,content_block:{type:'text',text:''}});
      emit('content_block_delta',{index,delta:{type:'text_delta',text:block.text}});
      if(block.citations)emit('content_block_delta',{index,delta:{type:'citations_delta',citation:block.citations[0]}});
      emit('content_block_stop',{index});
    }
    index++;
  }
  const usage=fail?{output_tokens:1000}:{output_tokens:1000,server_tool_use:{web_search_requests:uses}};
  emit('message_delta',{delta:{stop_reason:stop,stop_sequence:null},usage});
  emit('message_delta',{delta:{stop_reason:stop,stop_sequence:null},usage});
  emit('message_stop',{});
  res.end();
}

function responsesReply(res,body,stream,event,{uses,fail}) {
  const text=fail?'搜索失败：'+MARKER:MARKER+' 回答';
  const output=[];
  for(let i=0;i<uses;i++)output.push({
    type:'web_search_call',id:'ws_'+(i+1),status:'completed',
    action:{type:'search',query:`${SECRET}_${i+1}`},
  });
  if(fail)output.push({
    type:'web_search_call',id:'ws_fail',status:'failed',
    action:{type:'search',query:`${SECRET}_fail`},
  });
  const annotations=uses>0?[{type:'url_citation',url:SEARCH_URL+'1',title:'Example 1',start_index:0,end_index:16}]:[];
  const message={type:'message',role:'assistant',id:'msg_ws',status:'completed',
    content:[{type:'output_text',text,annotations}]};
  output.push(message);
  const usage={input_tokens:1000,output_tokens:1000,total_tokens:2000,
    tool_usage:{web_search:{num_requests:fail?0:uses}}};
  const response={id:'resp_ws',object:'response',model:body.model,created_at:1700000000,
    status:'completed',output,usage};
  if(!stream)return res.end(JSON.stringify(response));
  let sequence=0;
  const emit=(type,extra)=>event({type,sequence_number:sequence++,...extra},type);
  emit('response.created',{response:{...response,output:[],status:'in_progress',usage:null}});
  let outputIndex=0;
  for(let i=0;i<uses;i++){
    const item={type:'web_search_call',id:'ws_'+(i+1),status:'completed',
      action:{type:'search',query:`${SECRET}_${i+1}`}};
    emit('response.output_item.added',{output_index:outputIndex,item:{...item,status:'in_progress'}});
    emit('response.web_search_call.in_progress',{item_id:item.id,output_index:outputIndex});
    emit('response.web_search_call.searching',{item_id:item.id,output_index:outputIndex});
    emit('response.web_search_call.completed',{item_id:item.id,output_index:outputIndex});
    emit('response.web_search_call.completed',{item_id:item.id,output_index:outputIndex});
    emit('response.output_item.done',{output_index:outputIndex,item});
    outputIndex++;
  }
  if(fail){
    const item={type:'web_search_call',id:'ws_fail',status:'failed',
      action:{type:'search',query:`${SECRET}_fail`}};
    emit('response.output_item.added',{output_index:outputIndex,item:{...item,status:'in_progress'}});
    emit('response.web_search_call.in_progress',{item_id:item.id,output_index:outputIndex});
    emit('response.web_search_call.failed',{item_id:item.id,output_index:outputIndex});
    emit('response.output_item.done',{output_index:outputIndex,item});
    outputIndex++;
  }
  emit('response.output_item.added',{output_index:outputIndex,item:{...message,status:'in_progress',content:[]}});
  const place={item_id:message.id,output_index:outputIndex,content_index:0};
  emit('response.content_part.added',{...place,part:{type:'output_text',text:'',annotations:[]}});
  emit('response.output_text.delta',{...place,delta:text});
  emit('response.output_text.done',{...place,text});
  emit('response.content_part.done',{...place,part:message.content[0]});
  emit('response.output_item.done',{output_index:outputIndex,item:message});
  emit('response.completed',{response});
  res.end();
}

function geminiReply(res,body,stream,event,{uses,fail}) {
  const text=fail?'搜索失败：'+MARKER:MARKER+' 回答';
  const queries=[];
  for(let i=0;i<uses;i++)queries.push(`${SECRET}_${i+1}`);
  if(uses>0)queries.push(`${SECRET}_1`);
  const chunks=[];
  for(let i=0;i<uses;i++)chunks.push({web:{uri:SEARCH_URL+(i+1),title:'Example '+(i+1)}});
  const metadata={webSearchQueries:fail?[]:queries,groundingChunks:fail?[]:chunks};
  const candidate={index:0,content:{role:'model',parts:[{text}]},finishReason:'STOP',groundingMetadata:metadata};
  const usageMetadata={promptTokenCount:1000,candidatesTokenCount:1000,totalTokenCount:2000};
  if(!stream)return res.end(JSON.stringify({candidates:[candidate],usageMetadata}));
  event({candidates:[{...candidate,finishReason:null}],usageMetadata});
  event({candidates:[{index:0,content:{role:'model',parts:[]},finishReason:'STOP',groundingMetadata:metadata}],usageMetadata});
  res.end();
}

function holdReply(res,body,hold,holds) {
  res.writeHead(200,{'content-type':'text/event-stream'});
  res.flushHeaders();
  res.on('error',()=>{});
  const event=(item,type='')=>{
    if(res.writableEnded||res.destroyed)return;
    res.write((type?'event: '+type+'\n':'')+'data: '+JSON.stringify(item)+'\n\n');
  };
  const emit=(type,rest)=>event({type,...rest},type);
  emit('message_start',{message:{id:'msg_hold',type:'message',role:'assistant',model:body.model,content:[],
    usage:{input_tokens:1000,output_tokens:0}}});
  emit('content_block_start',{index:0,content_block:{type:'server_tool_use',id:'srvtoolu_hold',name:'web_search',input:{}}});
  emit('content_block_delta',{index:0,delta:{type:'input_json_delta',partial_json:JSON.stringify({query:`${SECRET}_1`})}});
  emit('content_block_stop',{index:0});
  const finishSearch=()=>{
    emit('content_block_start',{index:1,content_block:{
      type:'web_search_tool_result',tool_use_id:'srvtoolu_hold',
      content:[{type:'web_search_result',url:SEARCH_URL+'1',title:'Example 1',encrypted_content:'ENCRYPTED_RESULT_1'}],
    }});
    emit('content_block_stop',{index:1});
    emit('content_block_start',{index:2,content_block:{type:'text',text:''}});
    emit('content_block_delta',{index:2,delta:{type:'text_delta',text:`${MARKER} 回答`}});
    emit('content_block_stop',{index:2});
  };
  let released=false;
  const complete=()=>{
    if(released)return;
    released=true;
    finishSearch();
    emit('message_delta',{delta:{stop_reason:'end_turn',stop_sequence:null},
      usage:{output_tokens:1000,server_tool_use:{web_search_requests:1}}});
    emit('message_stop',{});
    if(!res.writableEnded)res.end();
  };
  if(hold==='WS_INFLIGHT'){holds.push(complete);return;}
  if(hold==='WS_HOLD_DISCONNECT'||hold==='WS_HOLD_TIMEOUT')return;
  if(hold==='WS_HOLD_INTERRUPT'){setTimeout(()=>res.destroy(),100);return;}
  if(hold==='WS_COMPLETED_INTERRUPT'){finishSearch();setTimeout(()=>res.destroy(),200);return;}
  if(hold==='WS_COMPLETED_TIMEOUT'){finishSearch();return;}
}

async function startSearchCloud(t,extras={}) {
  const calls=[],holds=[];
  const upstream=createServer(async(req,res)=>{
    const chunks=[];
    for await(const part of req)chunks.push(part);
    const body=JSON.parse(Buffer.concat(chunks));
    calls.push({headers:req.headers,url:req.url,body});
    const text=JSON.stringify([body.messages,body.input,body.contents,body.system,body.systemInstruction]);
    const hold=['WS_INFLIGHT','WS_HOLD_DISCONNECT','WS_HOLD_TIMEOUT','WS_HOLD_INTERRUPT',
      'WS_COMPLETED_INTERRUPT','WS_COMPLETED_TIMEOUT'].find(marker=>text.includes(marker));
    if(hold)return holdReply(res,body,hold,holds);
    const stream=body.stream===true||req.url.includes(':streamGenerateContent');
    res.writeHead(200,{'content-type':stream?'text/event-stream':'application/json'});
    const event=(item,type='')=>res.write((type?'event: '+type+'\n':'')+'data: '+JSON.stringify(item)+'\n\n');
    const sample=sampleFor(text);
    if(req.url==='/v1/chat/completions')return chatReply(res,body,stream,event,sample);
    if(req.url==='/v1/messages')return messagesReply(res,body,stream,event,sample);
    if(req.url==='/v1/responses')return responsesReply(res,body,stream,event,sample);
    if(req.url.startsWith('/v1beta/models/actual-gemini:'))return geminiReply(res,body,stream,event,sample);
    res.end();
  });
  upstream.listen(0,'127.0.0.1');
  await once(upstream,'listening');
  t.after(()=>{upstream.closeAllConnections();upstream.close();});
  const origin='http://127.0.0.1:'+upstream.address().port;
  const common={contextWindow:98304,maxTokens:4096,secret:'MODEL_KEY_TEST',structuredOutput:true,cost:{input:1.2,output:3.5}};
  const search={webSearch:true,searchCostPer1000:10};
  const models=[
    {...common,...search,id:'sky-chat',name:'Sky Chat',api:'openai-completions',endpoint:origin+'/v1/chat/completions'},
    {...common,...search,id:'sky-msg',name:'Sky Messages',api:'anthropic-messages',endpoint:origin+'/v1/messages'},
    {...common,...search,id:'sky-responses',name:'Sky Responses',api:'openai-responses',endpoint:origin+'/v1/responses'},
    {...common,...search,id:'sky-gemini',name:'Sky Gemini',api:'google-generative-ai',
      endpoint:origin+'/v1beta/models/actual-gemini:generateContent'},
    {...common,id:'sky-free',name:'Sky Free',api:'anthropic-messages',endpoint:origin+'/v1/messages',
      cost:{input:0,output:0},webSearch:true,searchCostPer1000:10},
    {...common,id:'sky-plain',name:'Sky Plain',api:'openai-completions',endpoint:origin+'/v1/chat/completions'},
    {...common,id:'sky-noprice-chat',name:'Sky No Price Chat',api:'openai-completions',
      endpoint:origin+'/v1/chat/completions',webSearch:true},
    {...common,id:'sky-noprice-msg',name:'Sky No Price Messages',api:'anthropic-messages',
      endpoint:origin+'/v1/messages',webSearch:true},
    {...common,id:'sky-noprice-responses',name:'Sky No Price Responses',api:'openai-responses',
      endpoint:origin+'/v1/responses',webSearch:true},
    {...common,id:'sky-noprice-gemini',name:'Sky No Price Gemini',api:'google-generative-ai',
      endpoint:origin+'/v1beta/models/actual-gemini:generateContent',webSearch:true},
  ];
  const f=await startCloud(t,{
    MODEL_KEY_TEST:'operator-key-do-not-copy',
    MODEL_REQUESTS_PER_DAY:'500',
    MODEL_CATALOG:JSON.stringify(models),
    ...extras,
  });
  return {...f,calls,holds};
}

function searchRequest(protocol,model,marker,stream,overrides={}) {
  if(protocol==='chat')return {
    path:'/v1/chat/completions',
    data:{model,messages:[{role:'user',content:marker}],max_tokens:100,stream,web_search_options:{},...overrides},
  };
  if(protocol==='messages')return {
    path:'/v1/messages',
    data:{model,max_tokens:100,messages:[{role:'user',content:marker}],stream,
      tools:[{type:'web_search_20250305'}],...overrides},
  };
  if(protocol==='responses')return {
    path:'/v1/responses',
    data:{model,input:marker,stream,tools:[{type:'web_search'}],...overrides},
  };
  return {
    path:`/v1beta/models/${model}${stream?':streamGenerateContent?alt=sse':':generateContent'}`,
    data:{contents:[{role:'user',parts:[{text:marker}]}],tools:[{google_search:{}}],...overrides},
  };
}

async function sendSearch(f,token,protocol,model,marker,stream=false,overrides={}) {
  const {path,data}=searchRequest(protocol,model,marker,stream,overrides);
  return f.send(path,{token,data});
}

async function waitDetail(f,session,id) {
  return waitFor(async()=>{
    const response=await f.send('/api/requests/'+id,session);
    if(response.status!==200)return false;
    const detail=await response.json();
    return detail.finish&&detail.finish!=='pending'&&detail.finish!=='unfinished'?detail:false;
  },15000);
}

async function accountSession(f,github,back) {
  const session=await f.browser(github,back);
  const {accountId}=await (await f.send('/api/auth/status',session)).json();
  return {session,accountId};
}

const createKey=(name,fields={})=>({action:'create',name,expiresAt:Date.now()+3600000,...fields});

async function consoleUser(f,user,back='/keys') {
  const {session,accountId}=await accountSession(f,user,back);
  const options={cookie:session.cookie,headers:{'X-Kiana-Account':accountId}};
  const change=async data=>{
    const response=await f.send('/api/account/keys',{...options,data});
    assert.equal(response.status,200,'key operation '+data.action);
    return response.json();
  };
  const list=async()=> (await (await f.send('/api/account/keys',options)).json()).keys;
  return {session,accountId,options,change,list};
}

test('four protocols account search uses and fees for fixed samples',{timeout:240000},async t=>{
  const f=await startSearchCloud(t);
  const owner=await accountSession(f,51);
  const device=await f.enroll(owner.session.cookie,'search device');
  for(const stream of [false,true]){
    for(const protocol of PROTOCOLS){
      for(const sample of SAMPLES){
        const label=`${protocol.key} ${sample.marker} stream=${stream}`;
        const response=await sendSearch(f,device.token,protocol.key,protocol.model,sample.marker,stream);
        assert.equal(response.status,200,label);
        const id=response.headers.get('x-kiana-request-id');
        assert.match(id,/^[A-Za-z0-9_-]{43}$/u,label);
        const text=await response.text();
        assert.ok(text.includes(MARKER),label);
        if(sample.marker==='WS_FAIL_SEARCH')assert.ok(text.includes('搜索失败'),label);
        if(sample.uses>0)assert.ok(text.includes('search.example'),label);
        const detail=await waitDetail(f,owner.session,id);
        assert.equal(detail.status,200,label);
        assert.equal(detail.finish,'completed',label);
        assert.equal(detail.errorClass,null,label);
        assert.equal(detail.model,protocol.model,label);
        assert.equal(detail.api,APIS[protocol.key],label);
        assert.equal(detail.source,'terminal',label);
        assert.equal(detail.deviceId,device.id,label);
        assert.equal(detail.admitted,1,label);
        assert.equal(detail.searchRequested,1,label);
        // Chat 接口每次请求只搜一次，也不报次数。引用几处来源都只算一次。
        const uses=protocol.key==='chat'?Math.min(sample.uses,1):sample.uses;
        assert.equal(detail.searchUses,uses,label);
        assert.equal(detail.searchCostMicros,uses*10000,label);
        assert.equal(detail.costMicros,4700+uses*10000,label);
        assert.equal(detail.inputTokens,1000,label);
        assert.equal(detail.outputTokens,1000,label);
        assert.equal(detail.cacheReadTokens,0,label);
        assert.equal(detail.cacheWriteTokens,0,label);
        assert.equal(detail.reasoningTokens,0,label);
        assert.ok(detail.priceVersion,label);
        assert.deepEqual(JSON.parse(detail.priceSnapshot),
          {input:1.2,output:3.5,cacheRead:0,cacheWrite:0,searchCostPer1000:10},label);
      }
    }
  }
  const pauseResponse=await sendSearch(f,device.token,'messages','sky-msg','WS_PAUSE_TURN',false);
  assert.equal(pauseResponse.status,200);
  const pauseId=pauseResponse.headers.get('x-kiana-request-id');
  const pause=await pauseResponse.json();
  assert.equal(pause.stop_reason,'pause_turn');
  const tool=pause.content.find(block=>block.type==='server_tool_use');
  assert.ok(tool);
  assert.equal(tool.name,'web_search');
  assert.ok(tool.input.query.includes(SECRET));
  const result=pause.content.find(block=>block.type==='web_search_tool_result');
  assert.ok(result);
  assert.equal(result.content[0].encrypted_content,'ENCRYPTED_RESULT_1');
  const textBlock=pause.content.find(block=>block.type==='text');
  assert.ok(textBlock);
  assert.ok(textBlock.text.includes(MARKER));
  assert.equal(textBlock.citations[0].encrypted_index,'ENC_INDEX');
  const pauseDetail=await waitDetail(f,owner.session,pauseId);
  assert.equal(pauseDetail.status,200);
  assert.equal(pauseDetail.finish,'completed');
  assert.equal(pauseDetail.searchUses,1);
  assert.equal(pauseDetail.searchCostMicros,10000);
  assert.equal(pauseDetail.costMicros,14700);

  const [history,csv,logs,accountExport]=await Promise.all([
    f.send('/api/usage/history',owner.session).then(response=>response.text()),
    f.send('/api/usage/export',owner.session).then(response=>response.text()),
    f.send('/api/requests?model=sky-msg',owner.session).then(response=>response.text()),
    f.send('/api/account/export?section=usage',owner.session).then(response=>response.text()),
  ]);
  const output=[history,csv,logs,accountExport,JSON.stringify(pauseDetail),f.log()].join('\n');
  for(const value of [SECRET,'ENCRYPTED_RESULT','ENC_INDEX','search.example']){
    assert.equal(output.includes(value),false,value);
  }
});

test('search tool whitelist, unpriced models and public catalog compatibility',{timeout:180000},async t=>{
  const f=await startSearchCloud(t);
  const owner=await accountSession(f,52);
  const device=await f.enroll(owner.session.cookie,'catalog device');
  const catalogResponse=await f.send('/api/models/providers/kiana?types=chat');
  assert.equal(catalogResponse.status,200);
  const catalog=await catalogResponse.json();
  const byId=new Map(catalog.models.map(model=>[model.id,model]));
  for(const id of ['sky-chat','sky-msg','sky-responses','sky-gemini','sky-free']){
    const model=byId.get(id);
    assert.ok(model,id);
    assert.equal(model.webSearch,true,id);
    assert.equal(model.searchCostPer1000,10,id);
    assert.equal(model.type,'chat',id);
    assert.equal(model.provider,'kiana',id);
    for(const field of ['type','provider','id','name','api','baseUrl','contextWindow','maxTokens',
      'reasoning','structuredOutput','input','cost','pricing']){
      assert.ok(field in model,id+' '+field);
    }
  }
  for(const id of ['sky-plain','sky-noprice-chat','sky-noprice-msg','sky-noprice-responses','sky-noprice-gemini']){
    const model=byId.get(id);
    assert.ok(model,id);
    assert.equal(model.webSearch,false,id);
    assert.equal('searchCostPer1000' in model,false,id);
  }
  assert.equal(JSON.stringify(catalog).includes('MODEL_KEY_TEST'),false);
  assert.equal(JSON.stringify(catalog).includes('actual-gemini'),false);

  const invalidTools=[
    {label:'messages extra field',protocol:'messages',model:'sky-msg',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search_20250305',name:'web_search',cache_control:{type:'ephemeral'}}]}},
    {label:'messages both domain lists',protocol:'messages',model:'sky-msg',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search_20250305',allowed_domains:['example.com'],blocked_domains:['spam.example']}]}},
    {label:'messages unknown tool',protocol:'messages',model:'sky-msg',code:'web_search_tool_denied',
      overrides:{tools:[{type:'bash_20250124'}]}},
    {label:'messages zero max uses',protocol:'messages',model:'sky-msg',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search_20250305',max_uses:0}]}},
    {label:'responses file search',protocol:'responses',model:'sky-responses',code:'web_search_tool_denied',
      overrides:{tools:[{type:'file_search'}]}},
    {label:'responses filters exclude',protocol:'responses',model:'sky-responses',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search',filters:{exclude_domains:['example.com']}}]}},
    {label:'responses null location',protocol:'responses',model:'sky-responses',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search',user_location:null}]}},
    {label:'chat web search tool',protocol:'chat',model:'sky-chat',code:'web_search_tool_denied',
      overrides:{tools:[{type:'web_search'}]}},
    {label:'chat bad context size',protocol:'chat',model:'sky-chat',code:'web_search_tool_denied',
      overrides:{web_search_options:{search_context_size:'extreme'}}},
    {label:'chat null location',protocol:'chat',model:'sky-chat',code:'web_search_tool_denied',
      overrides:{web_search_options:{user_location:null}}},
    {label:'chat null options',protocol:'chat',model:'sky-chat',code:'invalid_request',
      overrides:{web_search_options:null}},
    {label:'gemini url context',protocol:'gemini',model:'sky-gemini',code:'web_search_tool_denied',
      overrides:{tools:[{urlContext:{}}]}},
    {label:'gemini code execution',protocol:'gemini',model:'sky-gemini',code:'web_search_tool_denied',
      overrides:{tools:[{googleSearch:{},codeExecution:{}}]}},
    {label:'gemini search options',protocol:'gemini',model:'sky-gemini',code:'web_search_tool_denied',
      overrides:{tools:[{googleSearch:{foo:1}}]}},
  ];
  for(const item of invalidTools){
    const before=f.calls.length;
    const response=await sendSearch(f,device.token,item.protocol,item.model,'WS_NO_SEARCH',false,item.overrides);
    assert.equal(response.status,400,item.label);
    const payload=await response.json();
    assert.equal(payload.error,item.code,item.label);
    if(item.code==='web_search_tool_denied')assert.match(payload.message,/只允许联网搜索/u,item.label);
    assert.equal(f.calls.length,before,item.label);
  }

  for(const item of [
    {protocol:'chat',model:'sky-noprice-chat'},
    {protocol:'messages',model:'sky-noprice-msg'},
    {protocol:'responses',model:'sky-noprice-responses'},
    {protocol:'gemini',model:'sky-noprice-gemini'},
    {protocol:'chat',model:'sky-plain'},
  ]){
    const before=f.calls.length;
    const response=await sendSearch(f,device.token,item.protocol,item.model,'WS_NO_SEARCH',false);
    assert.equal(response.status,400,item.model);
    const payload=await response.json();
    assert.equal(payload.error,'web_search_unavailable',item.model);
    assert.match(payload.message,/不能联网搜索/u,item.model);
    assert.match(payload.message,/搜索价格/u,item.model);
    assert.equal(f.calls.length,before,item.model);
  }

  for(const item of [
    {tools:[{type:'web_search_20250305'}],max:5},
    {tools:[{type:'web_search_20250305',max_uses:100}],max:5},
    {tools:[{type:'web_search_20250305',max_uses:1,allowed_domains:['example.com'],
      user_location:{type:'approximate',city:'Shanghai',country:'CN'}}],max:1},
    {tools:[{type:'web_search_20250305',blocked_domains:['spam.example']}],max:5},
  ]){
    const response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false,{tools:item.tools});
    assert.equal(response.status,200);
    await response.text();
    const sent=f.calls.at(-1).body.tools[0];
    assert.equal(sent.name,'web_search');
    assert.equal(sent.max_uses,item.max);
    if(item.tools[0].allowed_domains)assert.deepEqual(sent.allowed_domains,item.tools[0].allowed_domains);
    if(item.tools[0].user_location)assert.deepEqual(sent.user_location,item.tools[0].user_location);
    if(item.tools[0].blocked_domains)assert.deepEqual(sent.blocked_domains,item.tools[0].blocked_domains);
  }
  const responsesAllowed=await sendSearch(f,device.token,'responses','sky-responses','WS_NO_SEARCH',false,{
    tools:[{type:'web_search',filters:{allowed_domains:['example.com']},search_context_size:'high',
      user_location:{type:'approximate',approximate:{city:'Shanghai',country:'CN'}}}],
  });
  assert.equal(responsesAllowed.status,200);
  await responsesAllowed.text();
  const responsesTool=f.calls.at(-1).body.tools[0];
  assert.deepEqual(responsesTool.filters,{allowed_domains:['example.com']});
  assert.equal(responsesTool.search_context_size,'high');
  assert.equal(responsesTool.user_location.approximate.city,'Shanghai');
  assert.equal(responsesTool.max_uses,undefined);
  const chatAllowed=await sendSearch(f,device.token,'chat','sky-chat','WS_NO_SEARCH',false,{
    web_search_options:{search_context_size:'low',user_location:{type:'approximate',approximate:{country:'CN'}}},
  });
  assert.equal(chatAllowed.status,200);
  await chatAllowed.text();
  const chatOptions=f.calls.at(-1).body.web_search_options;
  assert.equal(chatOptions.search_context_size,'low');
  assert.equal(chatOptions.user_location.approximate.country,'CN');
  for(const tools of [[{google_search:{}}],[{googleSearch:{}}]]){
    const response=await sendSearch(f,device.token,'gemini','sky-gemini','WS_NO_SEARCH',false,{tools});
    assert.equal(response.status,200);
    await response.text();
    assert.deepEqual(f.calls.at(-1).body.tools,tools);
  }
  const before=f.calls.length;
  const duplicate=await sendSearch(f,device.token,'gemini','sky-gemini','WS_NO_SEARCH',false,{
    tools:[{googleSearch:{},google_search:{}}],
  });
  assert.equal(duplicate.status,400);
  assert.equal((await duplicate.json()).error,'invalid_request');
  assert.equal(f.calls.length,before);
});

test('account, key and admin controls gate search immediately',{timeout:240000},async t=>{
  const f=await startSearchCloud(t,{ADMIN_GITHUB_IDS:'42'});
  const owner=await consoleUser(f,51);
  const device=await f.enroll(owner.session.cookie,'control device');
  const admin=await f.browser(42);

  let response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,200);
  await response.text();

  response=await f.send('/api/account/preferences',{
    cookie:owner.session.cookie,method:'PUT',data:{webSearchDisabled:true},
  });
  assert.equal(response.status,200);
  assert.equal((await response.json()).webSearchDisabled,1);
  let before=f.calls.length;
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,403);
  let payload=await response.json();
  assert.equal(payload.error,'web_search_user_disabled');
  assert.match(payload.message,/关闭了联网搜索/u);
  assert.equal(f.calls.length,before);
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false,{tools:[]});
  assert.equal(response.status,200);
  await response.text();
  response=await f.send('/api/account/preferences',{
    cookie:owner.session.cookie,method:'PUT',data:{webSearchDisabled:false},
  });
  assert.equal(response.status,200);
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,200);
  await response.text();

  const defaultKey=await owner.change(createKey('no search'));
  assert.equal((await owner.list()).find(key=>key.id===defaultKey.id).allowWebSearch,0);
  before=f.calls.length;
  response=await f.send('/v1/messages',{
    token:defaultKey.key,data:searchRequest('messages','sky-msg','WS_NO_SEARCH',false).data,
  });
  assert.equal(response.status,403);
  payload=await response.json();
  assert.equal(payload.error,'web_search_not_allowed');
  assert.match(payload.message,/接口密钥没有开启联网搜索/u);
  assert.equal(f.calls.length,before);
  response=await f.send('/v1/messages',{
    token:defaultKey.key,data:searchRequest('messages','sky-msg','WS_NO_SEARCH',false,{tools:[]}).data,
  });
  assert.equal(response.status,200);
  await response.text();
  const searchKey=await owner.change(createKey('search key',{allowWebSearch:true}));
  assert.equal((await owner.list()).find(key=>key.id===searchKey.id).allowWebSearch,1);
  response=await f.send('/v1/messages',{
    token:searchKey.key,data:searchRequest('messages','sky-msg','WS_NO_SEARCH',false).data,
  });
  assert.equal(response.status,200);
  await response.text();

  let config=await (await f.send('/api/admin/config',admin)).json();
  assert.equal(config.config.webSearch.disabled,false);
  assert.equal(config.config.webSearch.maxUses,null);
  assert.deepEqual(config.config.webSearch.models,{});
  let revision=config.revision;
  const put=async webSearch=>{
    const result=await f.send('/api/admin/config',{
      cookie:admin.cookie,method:'PUT',data:{revision,config:{...config.config,webSearch}},
    });
    assert.equal(result.status,200);
    const updated=await result.json();
    revision=updated.revision;
    config=updated;
    return updated;
  };
  await put({disabled:true,maxUses:null,models:{}});
  const disabledAt=Date.now();
  before=f.calls.length;
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,403);
  payload=await response.json();
  assert.equal(payload.error,'web_search_disabled');
  assert.match(payload.message,/管理员没有为这个模型开启联网搜索/u);
  assert.equal(f.calls.length,before);
  assert.ok(Date.now()-disabledAt<10000);

  await put({disabled:false,maxUses:null,models:{'sky-msg':{enabled:false}}});
  before=f.calls.length;
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,403);
  assert.equal((await response.json()).error,'web_search_disabled');
  assert.equal(f.calls.length,before);
  response=await sendSearch(f,device.token,'chat','sky-chat','WS_NO_SEARCH',false);
  assert.equal(response.status,200);
  await response.text();
  await put({disabled:false,maxUses:null,models:{}});

  const inflightResponse=await f.send('/v1/messages',{
    token:device.token,data:searchRequest('messages','sky-msg','WS_INFLIGHT',true).data,
  });
  assert.equal(inflightResponse.status,200);
  const inflightId=inflightResponse.headers.get('x-kiana-request-id');
  assert.match(inflightId,/^[A-Za-z0-9_-]{43}$/u);
  const inflightText=inflightResponse.text();
  await put({disabled:true,maxUses:null,models:{}});
  const offAt=Date.now();
  before=f.calls.length;
  response=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false);
  assert.equal(response.status,403);
  assert.equal((await response.json()).error,'web_search_disabled');
  assert.equal(f.calls.length,before);
  assert.ok(Date.now()-offAt<10000);
  await waitFor(()=>f.holds.length>0,5000);
  f.holds.shift()();
  assert.ok((await inflightText).includes(MARKER));
  const inflightDetail=await waitDetail(f,owner.session,inflightId);
  assert.equal(inflightDetail.status,200);
  assert.equal(inflightDetail.finish,'completed');
  assert.equal(inflightDetail.searchRequested,1);
  assert.equal(inflightDetail.searchUses,1);
  assert.equal(inflightDetail.searchCostMicros,10000);
  assert.equal(inflightDetail.costMicros,14700);
  await put({disabled:false,maxUses:null,models:{}});

  await put({disabled:false,maxUses:2,models:{}});
  const sentMax=async tools=>{
    const result=await sendSearch(f,device.token,'messages','sky-msg','WS_NO_SEARCH',false,{tools});
    assert.equal(result.status,200);
    await result.text();
    return f.calls.at(-1).body.tools[0];
  };
  assert.equal((await sentMax([{type:'web_search_20250305',max_uses:100}])).max_uses,2);
  assert.equal((await sentMax([{type:'web_search_20250305',max_uses:1}])).max_uses,1);
  assert.equal((await sentMax([{type:'web_search_20250305'}])).max_uses,2);
  await put({disabled:false,maxUses:null,models:{}});

  const usageKey=await owner.change(createKey('usage search key',{allowWebSearch:true,models:['sky-chat']}));
  const usageIds=[];
  for(const marker of ['WS_ONE_SEARCH','WS_NO_SEARCH']){
    const result=await sendSearch(f,usageKey.key,'chat','sky-chat',marker,false);
    assert.equal(result.status,200);
    usageIds.push(result.headers.get('x-kiana-request-id'));
    await result.text();
  }
  for(const id of usageIds){
    const detail=await waitDetail(f,owner.session,id);
    assert.equal(detail.finish,'completed');
  }
  const byKey=await (await f.send('/api/requests?key='+usageKey.id,owner.session)).json();
  assert.equal(byKey.rows.length,2);
  assert.ok(byKey.rows.every(row=>row.apiKeyId===usageKey.id&&row.source==='api_key'&&row.deviceId===null));
  const rowOne=byKey.rows.find(row=>row.searchUses===1);
  const rowZero=byKey.rows.find(row=>row.searchUses===0);
  assert.ok(rowOne);
  assert.ok(rowZero);
  assert.equal(rowOne.searchRequested,1);
  assert.equal(rowOne.searchCostMicros,10000);
  assert.equal(rowOne.costMicros,14700);
  assert.equal(rowZero.searchRequested,1);
  assert.equal(rowZero.searchCostMicros,0);
  assert.equal(rowZero.costMicros,4700);
  const byModel=await (await f.send('/api/requests?model=sky-chat&key='+usageKey.id,owner.session)).json();
  assert.equal(byModel.rows.length,2);
  const byDevice=await (await f.send('/api/requests?device='+device.id+'&model=sky-msg',owner.session)).json();
  assert.ok(byDevice.rows.length>0);
  assert.ok(byDevice.rows.every(row=>row.deviceId===device.id&&row.model==='sky-msg'));

  const history=await (await f.send('/api/usage/history',owner.session)).json();
  const usageRow=history.rows.find(row=>row.apiKey===usageKey.id);
  assert.ok(usageRow);
  assert.equal(usageRow.model,'sky-chat');
  assert.equal(usageRow.device,'');
  assert.equal(usageRow.requests,2);
  assert.equal(usageRow.succeeded,2);
  assert.equal(usageRow.inputTokens,2000);
  assert.equal(usageRow.outputTokens,2000);
  assert.equal(usageRow.costMicros,19400);
  assert.equal(usageRow.unknownCost,0);
  assert.equal(usageRow.searchUses,1);
  assert.equal(usageRow.searchCostMicros,10000);
  assert.equal(usageRow.unknownSearch,0);

  const csv=await (await f.send('/api/usage/export',owner.session)).text();
  const lines=csv.split('\r\n').filter(Boolean);
  assert.equal(lines[0],'day,model,device,requests,succeeded,inputTokens,outputTokens,cacheReadTokens,'
    +'cacheWriteTokens,reasoningTokens,costMicros,unknownCost,searchUses,searchCostMicros,unknownSearch,key');
  const csvRow=lines.find(line=>line.includes('"sky-chat"')&&line.endsWith(`"${usageKey.id}"`));
  assert.ok(csvRow);
  const cells=csvRow.split(',');
  assert.equal(cells.length,16);
  assert.match(cells[0],/^\d+$/u);
  assert.deepEqual(cells.slice(1),[
    '"sky-chat"','""','2','2','2000','2000','0','0','0','19400','0','1','10000','0',`"${usageKey.id}"`,
  ]);

  const accountUsage=await (await f.send('/api/account/export?section=usage',owner.session)).json();
  const exportedOne=accountUsage.rows.find(row=>row.id===usageIds[0]);
  assert.ok(exportedOne);
  assert.equal(exportedOne.search_requested,1);
  assert.equal(exportedOne.search_uses,1);
  assert.equal(exportedOne.search_cost_micros,10000);
  const exportedZero=accountUsage.rows.find(row=>row.id===usageIds[1]);
  assert.ok(exportedZero);
  assert.equal(exportedZero.search_requested,1);
  assert.equal(exportedZero.search_uses,0);
  assert.equal(exportedZero.search_cost_micros,0);
  const accountSettings=await (await f.send('/api/account/export?section=settings',owner.session)).json();
  assert.equal(accountSettings.rows[0].web_search_disabled,0);
});

test('search disconnect, timeout and upstream interruption are recorded as unknown or known, never zero',
  {timeout:240000},async t=>{
    const f=await startSearchCloud(t,{MODEL_SEARCH_TIMEOUT_MS:'1200',MODEL_REQUESTS_PER_DAY:'500'});
    const owner=await accountSession(f,61);
    const device=await f.enroll(owner.session.cookie,'failure device');
    const streamBody=marker=>({
      model:'sky-msg',max_tokens:100,stream:true,
      messages:[{role:'user',content:marker}],tools:[{type:'web_search_20250305'}],
    });
    const disconnect=async()=>{
      const controller=new AbortController();
      const response=await f.send('/v1/messages',{
        token:device.token,data:streamBody('WS_HOLD_DISCONNECT'),signal:controller.signal,
      });
      assert.equal(response.status,200);
      const id=response.headers.get('x-kiana-request-id');
      const reader=response.body.getReader();
      await Promise.race([reader.read().catch(()=>{}),delay(1000)]);
      controller.abort();
      reader.cancel().catch(()=>{});
      return id;
    };
    const readToEnd=async marker=>{
      const response=await f.send('/v1/messages',{token:device.token,data:streamBody(marker)});
      assert.equal(response.status,200);
      const id=response.headers.get('x-kiana-request-id');
      await response.text().catch(()=> '');
      return id;
    };
    const disconnectIds=await Promise.all(Array.from({length:20},()=>disconnect()));
    const timeoutIds=await Promise.all(Array.from({length:20},()=>readToEnd('WS_HOLD_TIMEOUT')));
    const interruptIds=await Promise.all(Array.from({length:20},()=>readToEnd('WS_HOLD_INTERRUPT')));
    const details=await Promise.all([...disconnectIds,...timeoutIds,...interruptIds]
      .map(id=>waitDetail(f,owner.session,id)));
    for(const detail of details){
      assert.equal(detail.searchRequested,1);
      assert.equal(detail.searchUses,null);
      assert.equal(detail.searchCostMicros,null);
      assert.equal(detail.costMicros,null);
      assert.equal(detail.costEstimated,0);
      assert.notEqual(detail.searchUses,0);
      assert.notEqual(detail.searchCostMicros,0);
    }
    for(const detail of details.slice(0,20)){
      assert.ok(['client_disconnected','timeout','upstream_error'].includes(detail.finish),detail.finish);
      if(detail.finish==='client_disconnected'){
        assert.equal(detail.status,499);
        assert.equal(detail.errorClass,'client_disconnected');
      }else if(detail.finish==='timeout'){
        assert.equal(detail.status,504);
        assert.equal(detail.errorClass,'upstream_timeout');
      }else{
        assert.equal(detail.status,502);
        assert.ok(['upstream_interrupted','upstream_stream_error'].includes(detail.errorClass),detail.errorClass);
      }
    }
    for(const detail of details.slice(20,40)){
      assert.equal(detail.status,504);
      assert.equal(detail.finish,'timeout');
      assert.equal(detail.errorClass,'upstream_timeout');
    }
    for(const detail of details.slice(40,60)){
      assert.equal(detail.status,502);
      assert.equal(detail.finish,'upstream_error');
      assert.equal(detail.errorClass,'upstream_interrupted');
    }
    const history=await (await f.send('/api/usage/history',owner.session)).json();
    assert.equal(history.totals.requests,60);
    assert.equal(history.totals.succeeded,0);
    assert.equal(history.totals.costMicros,0);
    assert.equal(history.totals.unknownCost,60);
    assert.equal(history.totals.searchUses,0);
    assert.equal(history.totals.searchCostMicros,0);
    assert.equal(history.totals.unknownSearch,60);

    const [completedInterruptId,completedTimeoutId]=await Promise.all([
      readToEnd('WS_COMPLETED_INTERRUPT'),
      readToEnd('WS_COMPLETED_TIMEOUT'),
    ]);
    const [completedInterrupt,completedTimeout]=await Promise.all([
      waitDetail(f,owner.session,completedInterruptId),
      waitDetail(f,owner.session,completedTimeoutId),
    ]);
    for(const detail of [completedInterrupt,completedTimeout]){
      assert.equal(detail.searchRequested,1);
      assert.equal(detail.searchUses,1);
      assert.equal(detail.searchCostMicros,10000);
      assert.equal(detail.costMicros,11225);
      assert.equal(detail.costEstimated,1);
      assert.equal(detail.inputTokens,1000);
      assert.equal(detail.outputTokens,7);
    }
    assert.equal(completedInterrupt.status,502);
    assert.equal(completedInterrupt.finish,'upstream_error');
    assert.equal(completedInterrupt.errorClass,'upstream_interrupted');
    assert.equal(completedTimeout.status,504);
    assert.equal(completedTimeout.finish,'timeout');
    assert.equal(completedTimeout.errorClass,'upstream_timeout');
    const after=await (await f.send('/api/usage/history',owner.session)).json();
    assert.equal(after.totals.requests,62);
    assert.equal(after.totals.succeeded,0);
    assert.equal(after.totals.costMicros,22450);
    assert.equal(after.totals.unknownCost,60);
    assert.equal(after.totals.searchUses,2);
    assert.equal(after.totals.searchCostMicros,20000);
    assert.equal(after.totals.unknownSearch,60);
  });

test('cost quota counts search fee and admits only five of twenty concurrent searches',
  {timeout:180000},async t=>{
    const f=await startSearchCloud(t,{
      MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'cost_micros',fiveHour:50000}),
      MODEL_REQUESTS_PER_DAY:'200',
    });
    const owner=await accountSession(f,71);
    const device=await f.enroll(owner.session.cookie,'quota device');
    const body={
      model:'sky-free',max_tokens:100,stream:false,
      messages:[{role:'user',content:'WS_ONE_SEARCH'}],
      tools:[{type:'web_search_20250305',max_uses:1}],
    };
    const responses=await Promise.all(Array.from({length:20},()=>
      f.send('/v1/messages',{token:device.token,data:body})));
    const ok=responses.filter(response=>response.status===200);
    const limited=responses.filter(response=>response.status===429);
    assert.equal(ok.length,5);
    assert.equal(limited.length,15);
    for(const response of ok){
      assert.ok((await response.text()).includes(MARKER));
    }
    for(const response of limited){
      const payload=await response.json();
      assert.equal(payload.error.type,'insufficient_quota');
      assert.equal(payload.error.code,'kiana_window_limit');
      assert.equal(payload.error.window,'five_hour');
      assert.equal(response.headers.get('x-kiana-quota-notice'),'five_hour');
    }
    assert.equal(f.calls.length,5);
    const ids=ok.map(response=>response.headers.get('x-kiana-request-id'));
    const details=await Promise.all(ids.map(id=>waitDetail(f,owner.session,id)));
    for(const detail of details){
      assert.equal(detail.status,200);
      assert.equal(detail.finish,'completed');
      assert.equal(detail.searchRequested,1);
      assert.equal(detail.searchUses,1);
      assert.equal(detail.searchCostMicros,10000);
      assert.equal(detail.costMicros,10000);
      assert.equal(detail.inputTokens,1000);
      assert.equal(detail.outputTokens,1000);
    }
    const quota=await (await f.send('/api/usage/quota',owner.session)).json();
    assert.equal(quota.unit,'cost_micros');
    const window=quota.windows.find(item=>item.window==='five_hour');
    assert.ok(window);
    assert.equal(window.limit,50000);
    assert.equal(window.used,50000);
    assert.equal(window.remaining,0);
  });

test('privacy copy explains search terms go to the model provider and nothing else is kept',()=>{
  const html=readFileSync(new URL('../web/welcome.html',import.meta.url),'utf8');
  const js=readFileSync(new URL('../web/welcome.js',import.meta.url),'utf8');
  const copy=html+'\n'+js;
  assert.match(copy,/使用联网搜索时，搜索词会发送给你所选的模型服务商/u);
  assert.match(copy,/Kiana 只记录搜索次数和费用，不保存搜索词、网址和搜索结果/u);
  assert.match(copy,/When web search is used, search terms are sent to the model provider you chose/iu);
  assert.match(copy,/Kiana records only the search count and cost, not search terms, URLs or search results/iu);
});
