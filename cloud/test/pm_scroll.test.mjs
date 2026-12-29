import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

// This exercises the actual DOM and layout without a server or Rust binary.
test('phone conversation keeps its reading anchor through tabs and updates',
  {skip:!process.env.KIANA_PLAYWRIGHT},async t=>{
    const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
    const browser=await chromium.launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
    t.after(()=>browser.close());
    const page=await browser.newPage({viewport:{width:390,height:700}});
    await page.setContent(`<main><section id="chat"><div id="scroll"><div id="welcome"></div>
      <div id="messages"></div></div><button id="pm-new-messages" hidden></button></section>
      <aside><div id="briefs"></div></aside></main>`);
    await page.addStyleTag({content:readFileSync(new URL('../../crates/kiana-server/src/daemon/desk/desk.css',import.meta.url),'utf8')});
    await page.addStyleTag({content:readFileSync(new URL('../web/pm.css',import.meta.url),'utf8')});
    await page.addStyleTag({content:'#messages {font:20px/30px sans-serif;white-space:pre-wrap}'});
    await page.addScriptTag({content:`
      const $=s=>document.querySelector(s), mobile=matchMedia('(max-width:825px)');
      const pmText=(zh,en)=>zh;
      const node=(tag,text,cls)=>{const el=document.createElement(tag);if(text!==undefined)el.textContent=text;if(cls)el.className=cls;return el;};
      const pmMarkdown=text=>document.createTextNode(text);
      const pair=()=>{const el=node('article'), answer=node('div',undefined,'answer');el.append(answer);return el;};
      let view={conversation:[]}, planning=null, mobileTab='chat', tab='active';
    `});
    await page.addScriptTag({content:readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8')});
    const source=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
    await page.addScriptTag({content:`
      renderCards=()=>document.querySelector('main').classList.toggle('show-projects',mobileTab!=='chat');
      ${source.slice(source.indexOf('function showTab(name)'),source.indexOf('function openLink()'))}
      ${source.slice(source.indexOf('mobile.onchange='),source.indexOf("window.addEventListener('hashchange'"))}
      document.querySelector('#pm-new-messages').onclick=chatLatest;
    `});
    const state=()=>page.evaluate(()=>{
      const s=document.querySelector('#scroll'),r=s.getBoundingClientRect();
      const p=document.caretPositionFromPoint?.(r.left+r.width/2,r.top+1);
      const old=document.caretRangeFromPoint?.(r.left+r.width/2,r.top+1);
      const n=p?.offsetNode??old?.startContainer,offset=p?.offset??old?.startOffset;
      return {text:n?.textContent,offset,top:s.scrollTop,unread:!document.querySelector('#pm-new-messages').hidden};
    });
    await page.evaluate(()=>{
      view.conversation=[{role:'pm',at:1,text:Array.from({length:200},(_,i)=>`Line ${i}: reading text`).join('\n')}];
      renderChat();document.querySelector('#scroll').scrollTop=1500;
    });
    const before=await state();
    for(const name of ['active','needs','history']){
      await page.evaluate(name=>{tabs[name]=name;showTab(name);showTab('chat');},name);
      const after=await state();
      assert.equal(after.text,before.text);assert.equal(after.offset,before.offset);assert.equal(after.top,before.top);
    }
    // A duplicate last message still counts as an append while reading.
    await page.evaluate(()=>{showTab('active');view.conversation.push({...view.conversation.at(-1)});renderChat();showTab('chat');});
    assert.equal((await state()).unread,true);
    await page.evaluate(()=>{chatUnread=false;chatNotice();});
    await page.evaluate(()=>{showTab('active');view.conversation.push({role:'pm',at:2,text:'new reply'});renderChat();showTab('chat');});
    const after=await state();
    assert.equal(after.text,before.text);assert.equal(after.offset,before.offset);assert.equal(after.unread,true);
    // Reflow while away and prepend earlier history; the same message and
    // text offset should remain at the top of the reading viewport.
    const bookmark=await page.evaluate(()=>chatCapture());
    await page.evaluate(()=>{
      showTab('needs');
      document.querySelector('#messages').style.fontSize='26px';
      document.querySelector('#scroll').style.width='240px';
      view.conversation.unshift({role:'user',at:0,text:'earlier history'});
      renderChat();showTab('chat');
    });
    const reflowed=await page.evaluate(()=>chatCapture());
    assert.equal(reflowed.key,bookmark.key);
    assert.ok(Math.abs(reflowed.offset-bookmark.offset)<40);
    // If the anchor leaves the window, the stored pixel position is the fallback.
    const fallback=await page.evaluate(()=>{
      const saved=chatCapture();showTab('history');
      view.conversation=[{role:'pm',at:4,text:'replacement\n'.repeat(300)}];
      renderChat();showTab('chat');
      return {expected:saved.top,actual:document.querySelector('#scroll').scrollTop};
    });
    assert.equal(fallback.actual,fallback.expected);
    // Cross the real CSS breakpoint while the chat is hidden and return.
    await page.evaluate(()=>showTab('active'));
    await page.setViewportSize({width:1000,height:700});
    await page.waitForFunction(()=>!mobile.matches&&chatBookmark===null);
    assert.equal(await page.locator('#chat').isVisible(),true);
    await page.setViewportSize({width:390,height:700});
    await page.waitForFunction(()=>mobile.matches&&chatBookmark!==null);
    assert.equal(await page.locator('#chat').isVisible(),false);
    await page.evaluate(()=>showTab('chat'));
    assert.equal(await page.locator('#chat').isVisible(),true);
    await page.click('#pm-new-messages');
    assert.equal((await state()).unread,false);
    assert.equal(await page.evaluate(()=>{const s=document.querySelector('#scroll');return s.scrollHeight-s.clientHeight-s.scrollTop<2;}),true);
    // Receiving another reply at the bottom keeps following without a notice.
    await page.evaluate(()=>{view.conversation.push({role:'pm',at:5,text:'latest'.repeat(100)});renderChat();});
    assert.equal((await state()).unread,false);
    assert.equal(await page.evaluate(()=>{const s=document.querySelector('#scroll');return s.scrollHeight-s.clientHeight-s.scrollTop<2;}),true);
    await page.evaluate(()=>{chatReset();view.conversation=[{role:'pm',at:3,text:'other account'}];renderChat();});
    assert.equal((await state()).unread,false);
  });
