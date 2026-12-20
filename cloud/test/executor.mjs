// The production Work planner, delegated tool, verifier, project ledger,
// relay and CLI run unmodified. Only model tokens and GitHub are fixtures.
import {once} from 'node:events';
import {createServer} from 'node:http';
import {execFileSync} from 'node:child_process';
import {writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {terminal} from './terminal.mjs';
import {waitFor} from './fixture.mjs';

export async function executor(t,cloud,owner,project='gallery',name='Builder'){
  const local=terminal(t,cloud.origin,name);
  const device=await local.login(cloud,owner);
  const model={action:'read',calls:[],results:[],workers:0};
  const upstream=createServer(async(req,res)=>{
    const parts=[];
    for await(const chunk of req)parts.push(chunk);
    const data=JSON.parse(Buffer.concat(parts));
    const names=(data.tools??[]).map(tool=>tool.function.name);
    const text=JSON.stringify(data.messages);
    let content=JSON.stringify({action:'dispatch',steps:['核对文件']});
    const choice={index:0,finish_reason:'stop'};
    model.calls.push(names);
    if(names.includes('read')){
      const replies=data.messages.filter(m=>m.role==='tool');
      if(replies.length){
        model.results.push(replies.at(-1));
        content='PRIVATE_SITE_RESULT';
      }else{
        model.workers++;
        if(model.hold)await model.hold;
        const name=model.action;
        const args=model.args??(name==='write'?{path:'reviewed.md',content:'approved'}:{path:'README.md'});
        const call={index:0,id:'action',type:'function',function:{name,arguments:JSON.stringify(args)}};
        Object.assign(choice,{delta:{tool_calls:[call]},finish_reason:'tool_calls'});
      }
    }else if(text.includes('Fulfill only this step')){
      content=text.includes('验收通过')?'现场报告':'核对说明即可';
    }else if(text.includes('只出计划')&&!names.length){
      content='计划先核对文件';
    }
    choice.delta??={role:'assistant',content};
    const body={id:'test',model:'local-test',created:0,object:'chat.completion.chunk',choices:[choice],
      usage:{prompt_tokens:11,completion_tokens:2,total_tokens:13}};
    res.writeHead(200,{'content-type':'text/event-stream'});
    res.end('data: '+JSON.stringify(body)+'\n\ndata: [DONE]\n\n');
  });
  upstream.listen(0,'127.0.0.1');
  await once(upstream,'listening');
  t.after(()=>{upstream.closeAllConnections();upstream.close();});
  const provider={api:'openai-completions',apiKey:'fixture-key',discoverModels:false,
    baseUrl:'http://127.0.0.1:'+upstream.address().port+'/v1',
    models:[{id:'local-test',name:'Local',input:['text'],contextWindow:64000,maxTokens:2048}]};
  writeFileSync(join(local.dir,'models.json'),JSON.stringify({providers:{fixture:provider}}));
  writeFileSync(join(local.dir,'settings.json'),JSON.stringify({defaultProvider:'fixture',defaultModel:'local-test',
    permissions:{mode:'default'}}));
  writeFileSync(join(local.cwd,'README.md'),'PRIVATE_LOCAL_CONTENT');
  const git=(...args)=>execFileSync('git',args,{cwd:local.cwd,env:local.env,stdio:'ignore'});
  git('init','-q');
  git('add','README.md');
  git('-c','user.email=test@localhost','-c','user.name=test','commit','-qm','site');
  await local.call(['work','link',project]);
  const status=async()=>JSON.parse(await local.call(['daemon','status','--json']));
  const deviceView=async()=>((await (await cloud.send('/api/devices',owner)).json()).devices.find(d=>d.id===device.id));
  const start=async (...args)=>{
    const run=local.run(['daemon','--executor','--allow-root',local.cwd,...args]);
    await waitFor(async()=>{
      if(run.child.exitCode!==null)throw Error('Executor exited: '+run.err.slice(0,180));
      const view=await deviceView();
      return view.online&&view.ceiling.projects.includes(project);
    },20000);
    return run;
  };
  return {...local,device,model,status,start,deviceView};
}
