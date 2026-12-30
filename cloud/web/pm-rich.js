'use strict';
// Render a small Markdown vocabulary using DOM nodes exclusively.
function pmMarkdown(text){
  const fragment=document.createDocumentFragment();
  const source=String(text);
  const lines=[];
  for(const match of source.matchAll(/([^\r\n]*)(\r\n|\n|\r|$)/gu)){
    if(match[0]===''&&match.index===source.length)break;
    lines.push({text:match[1],start:match.index,contentStart:match.index+match[0].length});
  }
  const opener=/^ {0,3}(`{3,}|~{3,})(.*)$/u;
  const closer=/^ {0,3}(`+|~+)[ \t]*$/u;
  const openings=[];
  for(let index=0;index<lines.length;index++){
    const found=opener.exec(lines[index].text);
    if(!found||(found[1][0]==='`'&&found[2].includes('`')))continue;
    let close=-1;
    for(let next=index+1;next<lines.length;next++){
      const match=closer.exec(lines[next].text);
      if(match&&match[1][0]===found[1][0]&&match[1].length>=found[1].length){close=next;break;}
    }
    if(close<0){
      const raw=document.createElement('p');raw.textContent=source;fragment.append(raw);return fragment;
    }
    openings.push({index,close,info:found[2].trim()});
    index=close;
  }
  const openingAt=new Map(openings.map(block=>[block.index,block]));
  for(let index=0;index<lines.length;index++){
    const line=lines[index].text;
    const block=openingAt.get(index);
    if(block){
      const pre=document.createElement('pre'),code=document.createElement('code');
      const language=/^([^\s`]+)(?:\s|$)/u.exec(block.info)?.[1];
      if(language&&/^[A-Za-z0-9_+-]+$/u.test(language))code.className='language-'+language;
      let content=source.slice(lines[index].contentStart,lines[block.close].start);
      content=content.replace(/(?:\r\n|\n|\r)$/u,'');
      code.textContent=content;pre.append(code);
      const copy=document.createElement('button');
      copy.type='button';copy.textContent=pmText('复制代码','Copy code');
      copy.addEventListener('click',async()=>{
        try{await navigator.clipboard.writeText(code.textContent);copy.textContent=pmText('已复制','Copied');}
        catch{
          copy.textContent=pmText('请手动选择复制','Select and copy manually');
          const selection=globalThis.getSelection?.();
          if(selection){selection.removeAllRanges();const range=document.createRange();range.selectNodeContents(code);selection.addRange(range);}
        }
      });
      fragment.append(pre,copy);index=block.close;
    }else if(/^ {0,3}(?:`{3,}|~{3,})/u.test(line)){
      const raw=document.createElement('p');raw.textContent=line;fragment.append(raw);
    }else if(/^\s*([-*]|\d+\.)\s+/u.test(line)){
      const pattern=/^\s*([-*]|\d+\.)\s+/u;
      const numbered=/^\s*\d+\./u.test(line);
      const list=document.createElement(numbered?'ol':'ul');
      while(index<lines.length&&pattern.test(lines[index].text)&&/^\s*\d+\./u.test(lines[index].text)===numbered){
        const item=document.createElement('li');
        item.append(pmInline(lines[index++].text.replace(pattern,'')));list.append(item);
      }
      fragment.append(list);index--;
    }else if(line.includes('|')&&/^\s*\|?[\s:|\-]+\|[\s:|\-]+$/u.test(lines[index+1]?.text??'')){
      const table=document.createElement('table');
      const headings=pmTableCells(line);
      const head=table.createTHead().insertRow();
      for(const heading of headings){const th=document.createElement('th');th.scope='col';th.append(pmInline(heading));head.append(th);}
      const body=table.createTBody();index+=2;
      while(index<lines.length&&lines[index].text.includes('|')){
        const row=body.insertRow(),cells=pmTableCells(lines[index++].text);
        headings.forEach((_,i)=>{
          const content=i===headings.length-1?cells.slice(i).join(' | '):(cells[i]??'');
          row.insertCell().append(pmInline(content));
        });
      }
      index--;const scroller=document.createElement('div');scroller.className='pm-rich-table';scroller.tabIndex=0;
      scroller.setAttribute('aria-label',pmText('表格','Table'));scroller.append(table);fragment.append(scroller);
    }else if(line.trim()){
      const heading=/^(#{1,3})\s+(.+)$/u.exec(line);
      const element=document.createElement(heading?'h'+(heading[1].length+2):'p');
      element.append(pmInline(heading?.[2]??line));fragment.append(element);
    }
  }
  return fragment;
}


function pmTableCells(row){
  let source=String(row).trim();
  if(source.startsWith('|'))source=source.slice(1);
  if(source.endsWith('|')){
    let slashes=0;
    for(let index=source.length-2;index>=0&&source[index]==='\\';index--)slashes++;
    if(slashes%2===0)source=source.slice(0,-1);
  }
  const cells=[];let cell='';
  for(let index=0;index<source.length;){
    if(source[index]==='\\'){
      let end=index;
      while(source[end]==='\\')end++;
      const count=end-index;
      if(source[end]==='|'){
        cell+='\\'.repeat(Math.floor(count/2));
        if(count%2)cell+='|';
        else{cells.push(cell.trim());cell='';}
        index=end+1;continue;
      }
      cell+='\\'.repeat(count);index=end;continue;
    }
    if(source[index]==='|'){cells.push(cell.trim());cell='';index++;continue;}
    cell+=source[index++];
  }
  cells.push(cell.trim());return cells;
}

function pmInline(text){
  const result=document.createDocumentFragment();
  const pattern=/(`[^`]+`)|(\*\*[^*]+\*\*)|(?:(!?)\[([^\]]+)\]\(([^\s)]+)\))/gu;
  let position=0;
  for(const found of text.matchAll(pattern)){
    result.append(text.slice(position,found.index));
    const [source,code,bold,image,label,href]=found;
    if(code||bold){
      const item=document.createElement(code?'code':'strong');
      item.textContent=code?code.slice(1,-1):bold.slice(2,-2);result.append(item);
    }else if(!image&&pmSafeLink(href)){
      const link=document.createElement('a');link.href=href;link.rel='noreferrer noopener';
      link.textContent=label;result.append(link);
    }else result.append(source);
    position=found.index+source.length;
  }
  result.append(text.slice(position));
  return result;
}

function pmSafeLink(href){
  if(href.startsWith('/')&&!href.startsWith('//')&&!/[\\\u0000-\u0020]/u.test(href))return true;
  try{const url=new URL(href);return url.protocol==='https:'&&!url.username&&!url.password;}
  catch{return false;}
}
