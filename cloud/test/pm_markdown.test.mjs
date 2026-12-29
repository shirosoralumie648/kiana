import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import vm from 'node:vm';

class Element {
  constructor(tag='fragment') { this.tagName=tag; this.children=[]; this.listeners={}; this._text=''; this.attributes={}; this.dataset={}; }
  append(...items) { for (const item of items) { if(item?.tagName==='fragment') this.children.push(...item.children); else if(item!==undefined&&item!==null) this.children.push(item); } }
  replaceChildren(...items) { this.children=[]; this._text=''; this.append(...items); }
  addEventListener(name,fn) { this.listeners[name]=fn; }
  setAttribute(name,value) { this.attributes[name]=String(value); }
  createTHead() { const head=new Element('thead');this.append(head);return head; }
  createTBody() { const body=new Element('tbody');this.append(body);return body; }
  insertRow() { const row=new Element('tr');this.append(row);return row; }
  insertCell() { const cell=new Element('td');this.append(cell);return cell; }
  set textContent(value) { this._text=String(value); this.children=[]; }
  get textContent() { return this._text+this.children.map(child=>child.textContent??String(child)).join(''); }
  get firstElementChild() { return this.children.find(child=>child instanceof Element); }
  get lastElementChild() { return this.children.filter(child=>child instanceof Element).at(-1); }
  querySelectorAll(selector) { const found=[]; const walk=el=>{for(const child of el.children)if(child instanceof Element){if(selector==='.answer'&&child.className==='answer')found.push(child);walk(child);}};walk(this);return found; }
  querySelector(selector) {
    const matches=el=>selector==='.answer'?el.className==='answer':false;
    for(const child of this.children) if(child instanceof Element){if(matches(child))return child;const nested=child.querySelector(selector);if(nested)return nested;}
    return null;
  }
  async click() { await this.listeners.click?.(); }
}

async function harness({clipboard=async()=>{},writeError=false}={}) {
  const selected={ranges:0,removeAllRanges(){this.ranges=0;},addRange(){this.ranges++;}};
  const document={createDocumentFragment:()=>new Element(),createElement:tag=>new Element(tag),
    createRange:()=>({selectNodeContents(){}})};
  const context={document,URL,pmText:(zh,en)=>zh,navigator:{clipboard:{writeText:async text=>{
    if(writeError)throw new Error('denied');await clipboard(text);
  }}},globalThis:null,getSelection:()=>selected};
  context.globalThis=context;
  vm.createContext(context);
  vm.runInContext(await readFile(new URL('../web/pm-rich.js',import.meta.url),'utf8'),context);
  const cardSource=await readFile(new URL('../web/pm-cards.js',import.meta.url),'utf8');
  context.view={conversation:[],};context.planning=null;context.mobile={matches:false};context.mobileTab='chat';
  const thread=new Element('section'),scroll={scrollHeight:0,scrollTop:0,clientHeight:0};
  context.$=selector=>selector==='#scroll'?scroll:selector==='#messages'?thread:{hidden:false};
  context.node=(tag,text='',className='')=>{const element=new Element(tag);element.className=className; if(text)element.textContent=text;return element;};
  context.pair=()=>{const row=new Element('article'),answer=new Element('div');answer.className='answer';row.append(answer);return row;};
  vm.runInContext(cardSource,context);
  return {context,thread,selected};
}

const nested='````markdown\n仅作示例，尚未验收\n```js\nconst ready = false;\n```\n不要发布，仍待验证\n````';

test('renderChat copies a nested fenced Markdown example as one exact inner block',async()=>{
  const writes=[];const h=await harness({clipboard:async text=>writes.push(text)});
  h.context.view.conversation=[{role:'pm',text:nested}];h.context.renderChat();
  const buttons=[];const codes=[];
  const walk=el=>{if(!(el instanceof Element))return;if(el.tagName==='button')buttons.push(el);if(el.tagName==='code')codes.push(el);for(const child of el.children)walk(child);};
  walk(h.thread);
  assert.equal(buttons.length,1);
  assert.equal(codes.length,1);
  assert.equal(codes[0].className,'language-markdown');
  await buttons[0].click();
  assert.equal(writes[0],'仅作示例，尚未验收\n```js\nconst ready = false;\n```\n不要发布，仍待验证');
  assert.equal(buttons[0].textContent,'已复制');
  h.context.view.conversation=[{role:'pm',text:nested}];h.context.renderChat();
  const reopened=[];const collect=el=>{if(!(el instanceof Element))return;if(el.tagName==='button')reopened.push(el);for(const child of el.children)collect(child);};
  collect(h.thread);assert.equal(reopened.length,1);
});

test('supports longer and tilde fences, two independent blocks, CRLF, and long Unicode text',async()=>{
  const h=await harness();
  const long=Array.from({length:90},(_,i)=>`中文对照第 ${i+1} 行`).join('\r\n');
  const source=`\`\`\`\`\`md\r\n${long}\r\n\`\`\`\`js\r\nconst x = 1;\r\n\`\`\`\`\r\ntail\r\n\`\`\`\`\`\n\n~~~text\nplain\n~~~\n\n\`\`\`\nsmall\n\`\`\`\n\n\`\`\`\`\nregular four\n\`\`\`\``;
  const result=h.context.pmMarkdown(source);
  const codes=[];const walk=el=>{if(!(el instanceof Element))return;if(el.tagName==='code')codes.push(el);for(const child of el.children)walk(child);};walk(result);
  assert.equal(codes.length,4);
  assert.equal(codes[0].className,'language-md');
  assert.equal(codes[0].textContent,`${long}\r\n\`\`\`\`js\r\nconst x = 1;\r\n\`\`\`\`\r\ntail`);
  assert.equal(codes[1].textContent,'plain');
  assert.equal(codes[2].textContent,'small');
  assert.equal(codes[3].textContent,'regular four');
  const independent=h.context.pmMarkdown('```text\nfirst block\n```\n\n````text\nsecond block\n````');
  const independentCodes=[];const gather=el=>{if(!(el instanceof Element))return;if(el.tagName==='code')independentCodes.push(el);for(const child of el.children)gather(child);};gather(independent);
  assert.deepEqual(independentCodes.map(code=>code.textContent),['first block','second block']);
});

test('does not close on short, mixed, or trailing-text fences and leaves unclosed input as text',async()=>{
  const h=await harness();
  const result=h.context.pmMarkdown('```js\nfirst\n``\n~~~\n```javascript extra\nlast\n````');
  const codes=[];const walk=el=>{if(!(el instanceof Element))return;if(el.tagName==='code')codes.push(el);for(const child of el.children)walk(child);};walk(result);
  assert.equal(codes.length,1);
  assert.equal(codes[0].textContent,'first\n``\n~~~\n```javascript extra\nlast');
  const indented=h.context.pmMarkdown('  ~~~js\n  value\n~~~   ');
  const indentedCode=indented.children.find(child=>child instanceof Element)?.children[0];
  assert.equal(indentedCode.textContent,'  value');
  const unclosed=h.context.pmMarkdown('```js\nfirst\n``\n~~~\n```javascript extra');
  assert.equal(unclosed.textContent,'```js\nfirst\n``\n~~~\n```javascript extra');
});

test('clipboard rejection gives manual selection guidance and selects code text',async()=>{
  const h=await harness({writeError:true});
  const result=h.context.pmMarkdown('```sh\necho safe\n```');
  const find=el=>el.children.find(child=>child instanceof Element&&child.tagName==='button')??el.children.map(child=>child instanceof Element?find(child):null).find(Boolean);
  const button=find(result);await button.click();
  assert.equal(button.textContent,'请手动选择复制');
  assert.equal(h.selected.ranges,1);
});

test('HTML remains text and language labels become safe class tokens',async()=>{
  const h=await harness();
  const result=h.context.pmMarkdown('```<svg/onload=alert(1)>\n<script>unsafe()</script>\n```');
  const code=result.children[0].children[0];
  assert.equal(code.className,undefined);
  assert.equal(code.textContent,'<script>unsafe()</script>');
});

test('unchanged snapshots keep the existing message DOM',async()=>{
  const h=await harness();
  h.context.view.conversation=[{role:'pm',at:1,text:'A long reply'}];
  h.context.renderChat();
  const original=h.thread.firstElementChild;
  h.context.renderChat();
  assert.equal(h.thread.firstElementChild,original);
});

test('an identical appended message is marked unread when reading older text',async()=>{
  const h=await harness();
  h.context.view.conversation=[{role:'pm',at:1,text:'Repeated reply'}];
  h.context.renderChat();
  vm.runInContext("mobile.matches=true;mobileTab='active';chatBookmark={atEnd:false,top:100}",h.context);
  h.context.view.conversation.push({...h.context.view.conversation[0]});
  h.context.renderChat();
  assert.equal(vm.runInContext('chatUnread',h.context),true);
});


test('tables retain escaped pipes, empty cells, row boundaries, and horizontal scrolling',async()=>{
  const h=await harness();
  const source=[
    '| Kind\\|Scope | Result | Note |',
    '| --- | --- | --- |',
    '| read\\|write | 未通过 | `a\\|b\\|c` and **x\\|y** |',
    '| multiple\\|pipes\\|stay | 通过 | padded text |',
    '|   |  | tail |',
    '| a\\\\|b | pair | slash run |',
    '| left | warning | retained | extra |'
  ].join('\n');
  const result=h.context.pmMarkdown(source);
  const found=[];const walk=el=>{if(!(el instanceof Element))return;found.push(el);for(const child of el.children)walk(child);};walk(result);
  const table=found.find(element=>element.tagName==='table');
  const rows=table.children.flatMap(section=>section.children);
  const cells=rows.map(row=>row.children.map(cell=>cell.textContent));
  assert.deepEqual(cells,[
    ['Kind|Scope','Result','Note'],
    ['read|write','未通过','a|b|c and x|y'],
    ['multiple|pipes|stay','通过','padded text'],
    ['','','tail'],
    ['a\\','b','pair | slash run'],
    ['left','warning','retained | extra']
  ]);
  const scroller=found.find(element=>element.className==='pm-rich-table');
  assert.ok(scroller);assert.equal(scroller.tabIndex,0);assert.equal(scroller.attributes['aria-label'],'表格');
  const css=await readFile(new URL('../web/pm-details.css',import.meta.url),'utf8');
  assert.match(css,/\.pm-rich-table\s*\{[^}]*overflow\s*:\s*auto/u);
});

test('LF, CRLF, and CR table rows stay distinct in live replies and serialized history',async()=>{
  const writes=[];const h=await harness({clipboard:async text=>writes.push(text)});
  for(const ending of ['\n','\r\n','\r']){
    const source=['| Scope | Check |','| --- | --- |','| read\\|write | 未通过 |','| write | 通过 |'].join(ending);
    const result=h.context.pmMarkdown(source);
    const table=result.children.find(element=>element instanceof Element&&element.tagName==='div')?.children[0];
    const body=table.children.find(element=>element.tagName==='tbody');
    assert.deepEqual(body.children.map(row=>row.children.map(cell=>cell.textContent)),[['read|write','未通过'],['write','通过']]);
  }
  const reply=['| Scope | Check |','| --- | --- |','| read\\|write | 未通过 |','| write | 通过 |','', '```js','const ready = false;','```'].join('\n');
  h.context.view.conversation=[{role:'pm',text:reply}];h.context.renderChat();
  const rendered=[];const collect=el=>{if(!(el instanceof Element))return;rendered.push(el);for(const child of el.children)collect(child);};collect(h.thread);
  assert.equal(rendered.filter(element=>element.tagName==='button').length,1);
  assert.equal(rendered.find(element=>element.className==='pm-rich-table').children[0].children[1].children[0].children[1].textContent,'未通过');
  const history=JSON.parse(JSON.stringify(h.context.view.conversation));
  h.context.view.conversation=history;h.context.renderChat();
  const reopened=[];const collectAgain=el=>{if(!(el instanceof Element))return;reopened.push(el);for(const child of el.children)collectAgain(child);};collectAgain(h.thread);
  assert.equal(reopened.find(element=>element.className==='pm-rich-table').children[0].children[1].children[0].children[1].textContent,'未通过');
  const copy=reopened.find(element=>element.tagName==='button');
  await copy.click();assert.equal(copy.textContent,'已复制');
  assert.deepEqual(writes,['const ready = false;']);
});
