// 用 node:vm 跑真实的 pm-sw.js，验证通知内容、收起、测试通知和点击落地页。
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../web/pm-sw.js',import.meta.url),'utf8');

function loadService(options={}){
  const shown=[],calls=[],listeners={},attempts=[];
  const notifications=options.notifications??[];
  const opened=[];
  const posted=[];
  const replies={
    '/api/pm/push?pause=1':options.pause??{pauseUntil:0},
    '/api/notices/wake':options.notices??{notification:false},
    '/api/usage/quota/alert':options.quota??{notification:false},
    '/api/pm/push?wake=2&partial=1':options.push??{enabled:false}
  };
  const sandbox={
    URL,URLSearchParams,AbortSignal,Response,
    fetch:async (url,settings={})=>{
      const path=String(url);
      calls.push(path);
      if(path==='/api/pm/push?ack=1'){
        posted.push(JSON.parse(settings.body));
        return {ok:true,json:async()=>({})};
      }
      let reply=Array.isArray(replies[path])?replies[path].shift():replies[path];
      if(path==='/api/pm/push?wake=2&partial=1'&&reply?.enabled!==false){
        reply={claimId:'claim-test',claimVersion:'version-test',wakeClaimed:true,...reply};
      }
      return {ok:true,json:async()=>reply};
    },
    self:{
      addEventListener:(type,handler)=>{listeners[type]=handler;},
      skipWaiting:async()=>{},
      location:{origin:'https://kiana.example'},
      registration:{
        showNotification:async(title,body)=>{
          attempts.push(body.data?.requestId);
          if(options.showError||options.failTag===body.tag||(options.failRequestId&&options.failRequestId===body.data?.requestId))throw new Error('notification failed');
          shown.push({title,...body,data:{...body.data}});
        },
        getNotifications:async()=>{
          if(options.getNotificationsError)throw new Error('unsupported');
          return notifications;
        }
      },
      clients:{
        claim:async()=>{},
        openWindow:async url=>{opened.push(url);},
        matchAll:async()=>options.pages??[]
      }
    }
  };
  vm.runInNewContext(source,sandbox,{filename:'pm-sw.js'});
  const push=async()=>{
    const waits=[];
    listeners.push({waitUntil:promise=>waits.push(promise)});
    await Promise.all(waits);
  };
  const click=async data=>{
    let done;
    let closed=false;
    listeners.notificationclick({
      notification:{data,close:()=>{closed=true;}},
      waitUntil:promise=>{done=promise;}
    });
    await done;
    assert.equal(closed,true);
  };
  return {shown,calls,opened,posted,push,click,attempts};
}

const disabled={notification:false};

test('只显示合法的事项，内容只有类别，不带项目名或命令',async()=>{
  const service=loadService({
    notices:disabled,quota:disabled,
    push:{enabled:true,event:'approval',items:[
      {kind:'approval',ticketId:'task-1',requestId:'ask-1',project:'secret-project',objective:'run secret command'},
      {kind:'review',ticketId:'task-2',project:'secret-project'},
      {kind:'accepted',ticketId:'task-3'},
      {kind:'approval',ticketId:'../escape',requestId:'ask-1'},
      {kind:'unknown',ticketId:'task-4'},
      {kind:'approval',ticketId:'task-5',requestId:'bad/id'},
      {kind:'review',ticketId:'task-6',requestId:'ask-6'}
    ]}
  });
  await service.push();
  assert.equal(service.shown.length,5);
  assert.deepEqual(service.shown.map(n=>n.data),[
    {tab:'needs',ticket:'task-1',kind:'approval',requestId:'ask-1'},
    {tab:'needs',ticket:'task-2',kind:'review',requestId:null},
    {tab:'history',ticket:'task-3',kind:'accepted',requestId:null},
    {tab:'needs',ticket:'task-5',kind:'approval',requestId:null},
    {tab:'needs',ticket:'task-6',kind:'review',requestId:'ask-6'}
  ]);
  assert.deepEqual(service.shown.map(n=>n.tag),[
    'kiana-work-approval-task-1-ask-1',
    'kiana-work-review-task-2',
    'kiana-work-accepted-task-3',
    'kiana-work-approval-task-5',
    'kiana-work-review-task-6-ask-6'
  ]);
  assert.deepEqual(service.shown.map(n=>n.body),[
    '有一项操作需要你审批。',
    '有一项工单未通过验收，请复核。',
    '一项工单已完成并通过验收。',
    '有一项操作需要你审批。',
    '有一项工单未通过验收，请复核。'
  ]);
  const text=JSON.stringify(service.shown);
  assert.equal(text.includes('secret-project'),false);
  assert.equal(text.includes('secret command'),false);
  assert.equal(text.includes('objective'),false);
});

test('已处理的事项按工单、类别和审批编号收起，不支持收起时仍显示新通知',async()=>{
  const closed=[];
  const notifications=[
    {data:{ticket:'task-1',kind:'approval',requestId:'ask-1'},close:()=>closed.push('task-1-ask-1')},
    {data:{ticket:'task-1',kind:'approval',requestId:'ask-2'},close:()=>closed.push('task-1-ask-2')},
    {data:{ticket:'task-1',kind:'review'},close:()=>closed.push('task-1-review')},
    {data:{ticket:'task-2',kind:'accepted'},close:()=>closed.push('task-2-accepted')},
    {data:{ticket:'task-3',kind:'approval'},close:()=>closed.push('task-3-approval')}
  ];
  const service=loadService({
    notices:disabled,quota:disabled,notifications,
    push:{enabled:true,event:'approval',items:[
      {kind:'approval',ticketId:'task-4',requestId:'ask-9'}
    ],resolved:[
      {kind:'approval',ticketId:'task-1',requestId:'ask-1'},
      {kind:'review',ticketId:'task-1'},
      {kind:'accepted',ticketId:'task-2'}
    ]}
  });
  await service.push();
  assert.deepEqual(closed,['task-1-ask-1','task-1-review','task-2-accepted']);
  assert.equal(service.shown.length,1);
  assert.equal(service.shown[0].data.ticket,'task-4');

  const unsupported=loadService({
    notices:disabled,quota:disabled,getNotificationsError:true,
    push:{enabled:true,event:'approval',items:[
      {kind:'approval',ticketId:'task-4',requestId:'ask-9'}
    ],resolved:[{kind:'approval',ticketId:'task-4',requestId:'ask-9'}]}
  });
  await unsupported.push();
  assert.equal(unsupported.shown.length,1);
  assert.equal(unsupported.shown[0].data.ticket,'task-4');
});

test('测试通知单独显示，不落入旧的单类别通知',async()=>{
  const service=loadService({
    notices:disabled,quota:disabled,
    push:{enabled:true,test:true,event:'accepted',deliveryCount:3,items:[]}
  });
  await service.push();
  assert.equal(service.shown.length,1);
  assert.equal(service.shown[0].tag,'kiana-work-test');
  assert.equal(service.shown[0].body,'测试通知：点开可检查通知设置。');
  assert.deepEqual(service.shown[0].data,{tab:'chat',test:true});

  const both=loadService({
    notices:disabled,quota:disabled,
    push:{enabled:true,test:true,event:'approval',items:[
      {kind:'approval',ticketId:'task-1',requestId:'ask-1'}
    ]}
  });
  await both.push();
  assert.deepEqual(both.shown.map(n=>n.tag),['kiana-work-test','kiana-work-approval-task-1-ask-1']);
});

test('两次唤醒共享已领取批次时不重复提醒，旧批次仍有一次兜底',async()=>{
  const service=loadService({notices:disabled,quota:disabled,push:[
    {enabled:true,wakeClaimed:true,event:'accepted',items:[
      {kind:'accepted',ticketId:'A'},{kind:'accepted',ticketId:'B'}]},
    {enabled:true,wakeClaimed:false,event:null,items:[]}
  ]});
  await service.push();
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.data.ticket),['A','B']);
  const legacy=loadService({notices:disabled,quota:disabled,push:[
    {enabled:true,wakeClaimed:true,event:'accepted',deliveryCount:2,items:[]},
    {enabled:true,wakeClaimed:false,event:null,items:[]}
  ]});
  await legacy.push();
  await legacy.push();
  assert.equal(legacy.shown.length,1);
  assert.equal(legacy.shown[0].tag,'kiana-work-accepted');
});

test('旧格式没有逐条事项时保留单类别通知和落地工单',async()=>{
  const combined=loadService({
    notices:disabled,quota:disabled,
    push:{enabled:true,event:'accepted',urgent:'approval',deliveryCount:5,ticketId:'task-9',items:[]}
  });
  await combined.push();
  assert.equal(combined.shown.length,1);
  assert.equal(combined.shown[0].tag,'kiana-work-approval');
  assert.equal(combined.shown[0].body,
    '有一项操作需要你审批。 多项工单已完成并通过验收。');
  assert.deepEqual(combined.shown[0].data,{tab:'needs',ticket:'task-9'});

  const invalid=loadService({
    notices:disabled,quota:disabled,
    push:{enabled:true,event:'accepted',deliveryCount:1,ticketId:'bad ticket',items:[]}
  });
  await invalid.push();
  assert.equal(invalid.shown.length,1);
  assert.equal(invalid.shown[0].body,'一项工单已完成并通过验收。');
  assert.deepEqual(invalid.shown[0].data,{tab:'history',ticket:null});

  const empty=loadService({notices:disabled,quota:disabled,push:{enabled:true,items:[]}});
  await empty.push();
  assert.equal(empty.shown.length,1);
  assert.equal(empty.shown[0].tag,'kiana-work-update');
  assert.deepEqual(empty.shown[0].data,{tab:'chat',ticket:null});
});

test('一项失败不阻止其他项，仅将失败项留在租约中重试',async()=>{
  const a={kind:'approval',ticketId:'task-a',requestId:'ask-a'};
  const b={kind:'approval',ticketId:'task-b',requestId:'ask-b'};
  const service=loadService({failRequestId:'ask-a',push:{enabled:true,partialAck:true,items:[a,b]}});
  await service.push();
  assert.deepEqual(service.attempts,['ask-a','ask-b']);
  assert.deepEqual(service.shown.map(n=>n.data.requestId),['ask-b']);
  assert.deepEqual(service.posted,[{partialClaim:'claim-test',partialVersion:'version-test',retryItems:[a]}]);
});

test('失败项重试时同批新到的 C 仍被尝试',async()=>{
  const a={kind:'approval',ticketId:'task-a',requestId:'ask-a'};
  const c={kind:'approval',ticketId:'task-c',requestId:'ask-c'};
  const service=loadService({failRequestId:'ask-a',push:{enabled:true,partialAck:true,items:[a,c]}});
  await service.push();
  assert.deepEqual(service.attempts,['ask-a','ask-c']);
  assert.deepEqual(service.shown.map(n=>n.data.requestId),['ask-c']);
  assert.deepEqual(service.posted[0].retryItems,[a]);
});

test('旧服务端不支持部分确认时仍尝试后续项并保留整批',async()=>{
  const service=loadService({failRequestId:'ask-a',push:{enabled:true,items:[
    {kind:'approval',ticketId:'task-a',requestId:'ask-a'},
    {kind:'approval',ticketId:'task-b',requestId:'ask-b'}
  ]}});
  await assert.rejects(service.push());
  assert.deepEqual(service.attempts,['ask-a','ask-b']);
  assert.deepEqual(service.posted,[]);
});

test('溢出提示链接到工作台，显示失败会单独重试',async()=>{
  const item={kind:'approval',ticketId:'task',requestId:'ask'};
  const push={enabled:true,partialAck:true,items:[item],overflow:true};
  const service=loadService({push});
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.tag),['kiana-work-approval-task-ask','kiana-work-overflow']);
  assert.match(service.shown[1].body,/提醒未逐条显示/);
  await service.click(service.shown[1].data);
  assert.deepEqual(service.opened,['/pm#needs']);
  const failure=loadService({push,failTag:'kiana-work-overflow'});
  await failure.push();
  assert.deepEqual(failure.posted,[{partialClaim:'claim-test',partialVersion:'version-test',retryItems:[],retryOverflow:true}]);
});

test('重放只跳过仍显示的同一审批实例，不关闭重新提出的审批',async()=>{
  const a={kind:'approval',ticketId:'task',requestId:'ask',instanceId:'new'};
  const shown={tag:'kiana-work-approval:task:ask:new',data:{ticket:'task',claimId:'claim-test',...a},close:()=>assert.fail('new instance closed')};
  const service=loadService({notifications:[shown],push:{enabled:true,partialAck:true,items:[a],
    resolved:[{...a,instanceId:'old'}]}});
  await service.push();
  assert.deepEqual(service.shown,[]);
  assert.deepEqual(service.posted,[{partialClaim:'claim-test',partialVersion:'version-test',retryItems:[]}]);
  const later=loadService({notifications:[shown],push:{enabled:true,partialAck:true,claimId:'next-claim',items:[a]}});
  await later.push();
  assert.equal(later.shown[0].data.claimId,'next-claim');
});

test('同一请求的两个审批实例有独立标签，关闭旧实例保留当前实例',async()=>{
  const common={kind:'approval',ticketId:'task',requestId:'ask'};
  const old={...common,instanceId:'old'};
  const current={...common,instanceId:'new'};
  const closed=[];
  const notifications=[old,current,{...common}].map(item=>({
    data:{ticket:item.ticketId,...item},close:()=>closed.push(item.instanceId??'legacy')
  }));
  const service=loadService({notifications,push:{enabled:true,partialAck:true,items:[old,current]}});
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.tag),['kiana-work-approval:task:ask:old','kiana-work-approval:task:ask:new']);
  const resolved=loadService({notifications,push:{enabled:true,wakeClaimed:false,resolved:[old]}});
  await resolved.push();
  assert.deepEqual(closed,['old']);
});

test('空唤醒不重复显示旧类别',async()=>{
  const service=loadService({push:[{enabled:true,items:[{kind:'approval',ticketId:'task-a',requestId:'ask-a'}]},
    {enabled:true,wakeClaimed:false,items:[],event:'approval',ticketId:'task-a'}]});
  await service.push();
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.data.requestId),['ask-a']);
});

test('通知中心和额度提醒纳入同一租约，展示后确认',async()=>{
  const service=loadService({push:{enabled:true,event:null,notice:true,quota:true,items:[]}});
  await service.push();
  assert.deepEqual(service.calls,['/api/pm/push?pause=1','/api/pm/push?wake=2&partial=1','/api/pm/push?pause=1','/api/pm/push?pause=1','/api/pm/push?pause=1','/api/pm/push?ack=1']);
  assert.deepEqual(service.shown.map(n=>n.tag),['kiana-notices','kiana-quota']);
  assert.deepEqual(service.posted,[{ackClaim:'claim-test',ackVersion:'version-test'}]);
});

test('点开通知直达对应工单，重新登录后回到处理页',async()=>{
  const service=loadService({notices:disabled,quota:disabled});
  await service.click({tab:'needs',ticket:'task-1',kind:'approval',requestId:'ask-1'});
  assert.deepEqual(service.opened,['/ticket?id=task-1']);

  await service.click({tab:'chat',test:true});
  assert.equal(service.opened.at(-1),'/pm#settings');
  await service.click({notices:true});
  assert.equal(service.opened.at(-1),'/notices');
  await service.click({quota:true});
  assert.equal(service.opened.at(-1),'/usage');
});

test('点开测试通知通知已打开的管家窗口并聚焦',async()=>{
  const calls=[];
  const page={
    url:'https://kiana.example/pm#needs',
    postMessage:message=>{calls.push(['message',message]);},
    focus:async()=>{calls.push(['focus']);}
  };
  const ignored=[
    {url:'https://other.example/pm',postMessage:()=>calls.push(['foreign']),focus:async()=>{}},
    {url:'https://kiana.example/usage',postMessage:()=>calls.push(['usage']),focus:async()=>{}}
  ];
  const service=loadService({notices:disabled,quota:disabled,pages:[...ignored,page]});
  await service.click({tab:'chat',test:true});
  assert.deepEqual(JSON.parse(JSON.stringify(calls)),[
    ['message',{type:'work-notification-settings'}],['focus']
  ]);
  assert.deepEqual(service.opened,[]);

  const cold=loadService({notices:disabled,quota:disabled});
  await cold.click({tab:'chat',test:true});
  assert.deepEqual(cold.opened,['/pm#settings']);
});

test('点开非法或缺失工单时退回家管页面并通知已打开的页面',async()=>{
  const focused=[];
  const page={url:'https://kiana.example/pm',focus:async()=>{focused.push('focus');},postMessage:msg=>{focused.push(msg);}};
  const service=loadService({notices:disabled,quota:disabled,pages:[page]});
  await service.click({tab:'needs',ticket:'../evil'});
  assert.deepEqual(service.opened,[]);
  assert.deepEqual(JSON.parse(JSON.stringify(focused)),[{type:'work-tab',tab:'needs'},'focus']);

  const fresh=loadService({notices:disabled,quota:disabled});
  await fresh.click({tab:'history'});
  assert.deepEqual(fresh.opened,['/pm#history']);
});

test('常用设备登录过期后，额度和公告提醒随管家通知一起到',async()=>{
  const service=loadService({push:{enabled:true,event:null,notice:true,quota:true,items:[]}});
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.tag),['kiana-notices','kiana-quota']);
  await service.click(service.shown[0].data);
  await service.click(service.shown[1].data);
  assert.deepEqual(service.opened,['/notices','/usage']);

  const both=loadService({push:{enabled:true,event:'approval',quota:true,items:[
    {kind:'approval',ticketId:'task-1',requestId:'ask-1'}
  ]}});
  await both.push();
  assert.deepEqual(both.shown.map(n=>n.tag),['kiana-quota','kiana-work-approval-task-1-ask-1']);
});


test('在途推送在暂停时不读取或显示提醒，恢复后重新检查',async()=>{
  const service=loadService({pause:[{pauseUntil:Date.now()+60000},{pauseUntil:0},{pauseUntil:Date.now()+60000}],push:{enabled:true,items:[{kind:'approval',ticketId:'task-1'}]}});
  await service.push();
  assert.deepEqual(service.calls,['/api/pm/push?pause=1']);
  await service.push();
  assert.equal(service.shown.length,0);
  assert.deepEqual(service.posted,[]);
});

test('展示失败不确认租约，允许服务端稍后重投',async()=>{
  const service=loadService({showError:true,push:{enabled:true,event:'approval',
    items:[{kind:'approval',ticketId:'task-1',requestId:'ask-1'}]}});
  await assert.rejects(service.push());
  assert.deepEqual(service.posted,[]);
});

test('暂停后恢复的普通交付只显示一份摘要，审批仍独立',async()=>{
  const service=loadService({push:{enabled:true,event:'approval',pauseSummaryCount:3,
    items:[{kind:'approval',ticketId:'task-1',requestId:'ask-1'}]}});
  await service.push();
  assert.deepEqual(service.shown.map(n=>n.tag),['kiana-work-approval-task-1-ask-1','kiana-work-pause-summary-claim-test']);
  assert.equal(service.shown[1].body,'多项工单已完成并通过验收。');
  assert.deepEqual(service.posted,[{ackClaim:'claim-test',ackVersion:'version-test'}]);
});
