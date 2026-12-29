import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
const handlers=source.slice(source.indexOf("for(const item of document.querySelectorAll('#suggestions button'))"),source.indexOf("for(const item of document.querySelectorAll('[data-tab]')"));
function sandbox(){
  const buttons=['有哪些项目','查看进度','帮助'].map(textContent=>({textContent,addEventListener(type,fn){this[type]=fn;}}));
  const calls={saves:0,warnings:0,focus:0};
  const input={value:'',focus(){calls.focus++;}};
  const context=vm.createContext({document:{querySelectorAll:()=>buttons},input,pmText:zh=>zh,warn:()=>calls.warnings++,saveDraft:()=>calls.saves++,controls:()=>{}});
  vm.runInContext('let busy=false,composing=false;',context);vm.runInContext(handlers,context);
  return {buttons,input,calls,run:js=>vm.runInContext(js,context)};
}
test('suggestions preserve any draft and composition; empty composer accepts without sending',()=>{
  for(const index of [0,1,2]){
    for(const value of ['已有中文\n下一行  ','  \n','']){
      const {buttons,input,calls}=sandbox();input.value=value;buttons[index].onclick();
      assert.equal(input.value,value||buttons[index].textContent);
      assert.equal(calls.saves,value?0:1);assert.equal(calls.warnings,value?1:0);
    }
    const page=sandbox();page.run('composing=true');let prevented=false;page.buttons[index].pointerdown({preventDefault(){prevented=true;}});page.buttons[index].onclick();
    assert.equal(prevented,true);assert.equal(page.input.value,'');assert.equal(page.calls.focus,0);assert.equal(page.calls.saves,0);
    page.run('composing=false;busy=true');page.buttons[index].onclick();assert.equal(page.input.value,'');
  }
});

test('actual PM page keeps drafts and undo across suggestions on desktop and phone',
  {skip:!process.env.KIANA_PLAYWRIGHT,timeout:60000},async t=>{
  const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await chromium.launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
  t.after(()=>browser.close());
  for(const mobile of [false,true]){
    const locale=mobile?'zh-CN':'en-US';
    const context=await browser.newContext(mobile?{viewport:{width:390,height:844},isMobile:true,hasTouch:true,locale}:{viewport:{width:1200,height:800},locale});
    const page=await context.newPage();let owner='alice',posts=0,hold=false,releasePost;
    const postHeld=new Promise(resolve=>{releasePost=resolve;});
    const snapshot={revision:1,conversation:[],tickets:[],preferences:{project:null,model:null,autoRead:false},devices:[]};
    await page.route('**/*',async route=>{
      const url=new URL(route.request().url());
      if(url.pathname==='/api/pm'){
        if(route.request().method()==='POST'){posts++;if(hold)await postHeld;}
        return route.fulfill({status:200,contentType:'application/json',headers:{'X-Kiana-Account':owner,'X-Kiana-Expires':String(Date.now()+600000)},body:JSON.stringify(snapshot)});
      }
      const name=url.pathname==='/pm'?'pm.html':url.pathname.slice(1);
      if(!/^[a-z0-9.-]+$/u.test(name))return route.fulfill({status:404});
      try{
        const shared={'pm-kit.js':'desk-kit.js','desk.css':'desk.css'};
      const path=shared[name]?'../../crates/kiana-server/src/daemon/desk/'+shared[name]:'../web/'+name;
        const body=readFileSync(new URL(path,import.meta.url));
        return route.fulfill({status:200,contentType:name.endsWith('.js')?'application/javascript':name.endsWith('.css')?'text/css':'text/html',body});
      }catch{return route.fulfill({status:404});}
    });
    const deskCss=page.waitForResponse(response=>new URL(response.url()).pathname==='/desk.css');
  await page.goto('http://localhost/pm');
  assert.equal((await deskCss).status(),200);
    const input=page.locator('#composer textarea'),buttons=page.locator('#suggestions button');
    for(let i=0;i<3;i++){
      for(const value of ['中文第一行\n第二行  ','  \n','']){
        await input.fill(value);await buttons.nth(i).click();
        assert.equal(await input.inputValue(),value||await buttons.nth(i).textContent());
        if(value)assert.match(await page.locator('#notice').textContent(),mobile?/已有草稿/:/has a draft or an active composition/);
        assert.equal(posts,0);
      }
    }
    await input.fill('中文草稿\n末尾  ');await page.reload();
    assert.equal(await input.inputValue(),'中文草稿\n末尾  ');await buttons.nth(1).click();await page.reload();
    assert.equal(await input.inputValue(),'中文草稿\n末尾  ');
    await page.locator('#pm-draft').uncheck();await buttons.nth(2).click();assert.equal(await input.inputValue(),'中文草稿\n末尾  ');
    await page.reload();assert.equal(await input.inputValue(),'');
    await input.fill('');await input.focus();await page.keyboard.insertText('撤销中文');await buttons.nth(0).click();
    assert.equal(await input.inputValue(),'撤销中文');await input.focus();await page.keyboard.press('Control+z');assert.equal(await input.inputValue(),'');
    await input.focus();await input.dispatchEvent('compositionstart');
    const prevented=await buttons.nth(1).evaluate(el=>!el.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,cancelable:true,pointerType:'touch'})));
    assert.equal(prevented,true);await buttons.nth(1).evaluate(el=>el.click());assert.equal(await input.inputValue(),'');
    await input.dispatchEvent('compositionend');
    await page.locator('#pm-draft').check();await input.fill('alice 私有');
    owner='bob';await page.reload();assert.equal(await input.inputValue(),'');
    assert.equal(posts,0);
    hold=true;await input.fill('正在提交');await page.locator('#send').click();
    await page.waitForFunction(()=>document.querySelector('#composer textarea').readOnly);
    for(let i=0;i<3;i++){assert.equal(await buttons.nth(i).isDisabled(),true);await buttons.nth(i).evaluate(el=>el.click());}
    assert.equal(await input.inputValue(),'正在提交');assert.equal(posts,1);releasePost();
    await page.waitForFunction(()=>!document.querySelector('#composer textarea').readOnly);await context.close();
  }
});
