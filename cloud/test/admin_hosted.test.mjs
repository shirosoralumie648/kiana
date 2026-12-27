import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import {hostedModelFromForm,renameHostedRefs,replaceHosted} from '../web/admin-hosted.js';

test('editing a hosted model keeps the optional fields the form does not show',()=>{
  const base={id:'a',name:'A',api:'openai-completions',contextWindow:100,maxTokens:20,
    structuredOutput:true,cost:{input:1,output:2,cacheRead:3,cacheWrite:4},
    images:true,webSearch:true,searchCostPer1000:12.5,pricing:'unlisted',
    thinkingLevelMap:{high:'deep'},endpoint:'https://x.invalid/v1',secret:'MODEL_KEY_A'};
  const model=hostedModelFromForm(base,{id:'a',name:'A renamed',api:'openai-completions',
    contextWindow:100,maxTokens:20,structuredOutput:true,input:1,output:2,
    endpoint:'https://x.invalid/v1',secret:'MODEL_KEY_A'});
  assert.equal(model.name,'A renamed');
  assert.deepEqual(model.cost,{input:1,output:2,cacheRead:3,cacheWrite:4});
  assert.equal(model.images,true);
  assert.equal(model.webSearch,true);
  assert.equal(model.searchCostPer1000,12.5);
  assert.equal(model.pricing,'unlisted');
  assert.deepEqual(model.thinkingLevelMap,{high:'deep'});
  const fresh=hostedModelFromForm(undefined,{id:'b',name:'B',api:'openai-completions',
    contextWindow:100,maxTokens:20,structuredOutput:false,input:1,output:2,
    endpoint:'https://x.invalid/v1',secret:'MODEL_KEY_B'});
  assert.deepEqual(fresh.cost,{input:1,output:2});
  assert.equal('images' in fresh,false);
  assert.equal('thinkingLevelMap' in fresh,false);
});

test('saving an edited hosted model replaces the original row and renaming rewrites references',()=>{
  const list=[{id:'a',name:'A'},{id:'b',name:'B'}];
  const replaced=replaceHosted(list,'a',{id:'a2',name:'A'});
  assert.deepEqual(replaced.map(model=>model.id),['a2','b']);
  assert.equal(replaced.length,2);
  const added=replaceHosted(list,null,{id:'c',name:'C'});
  assert.deepEqual(added.map(model=>model.id),['a','b','c']);
  assert.deepEqual(renameHostedRefs(['a','b'],'a','a2'),['a2','b']);
  assert.deepEqual(renameHostedRefs(['a','b'],'a','a'),['a','b']);
  assert.deepEqual(renameHostedRefs(['a','b'],'a',undefined),['b']);
});

test('the admin page explains how to set model secrets and wires the hosted model helpers',()=>{
  const html=readFileSync(new URL('../web/admin.html',import.meta.url),'utf8');
  const js=readFileSync(new URL('../web/admin.js',import.meta.url),'utf8');
  assert.match(html,/id="hosted-model-help"/);
  assert.match(html,/npx wrangler secret put MODEL_KEY_/);
  assert.match(html,/deploy:setup/);
  assert.match(js,/from '\.\/admin-hosted\.js'/);
  assert.match(js,/replaceHosted\(hostedModels,editingHostedId,model\)/);
  assert.match(js,/dropHostedRefs\(editingHostedId,model\.id\)/);
  assert.match(js,/delete copy\.keyConfigured/);
  assert.match(js,/keyConfigured/);
});

test('the hosted model form rejects empty numbers and only probes saved models',()=>{
  const html=readFileSync(new URL('../web/admin.html',import.meta.url),'utf8');
  const js=readFileSync(new URL('../web/admin.js',import.meta.url),'utf8');
  assert.match(js,/class FormError extends Error/);
  assert.match(js,/numberField\('hosted-context','contextWindow'\)/);
  assert.match(js,/numberField\('hosted-max','maxTokens'\)/);
  assert.match(js,/numberField\('hosted-input','输入价格'\)/);
  assert.match(js,/这个模型还没有保存/);
  assert.match(js,/已存在编号为/);
  assert.match(html,/id="hosted-context"[^>]*required/);
  assert.match(html,/id="hosted-input"[^>]*required/);
});
