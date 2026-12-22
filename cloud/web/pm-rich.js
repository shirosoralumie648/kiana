'use strict';
// Render a small Markdown vocabulary using DOM nodes exclusively.
function pmMarkdown(text){
  const fragment=document.createDocumentFragment();
  const lines=String(text).split(/\r?\n/u);
  for(let index=0;index<lines.length;index++){
    const line=lines[index];
    if(line.startsWith('```')){
      const pre=document.createElement('pre'), code=document.createElement('code');
      const content=[];
      while(++index<lines.length && !lines[index].startsWith('```'))content.push(lines[index]);
      code.textContent=content.join('\n');pre.append(code);
      const copy=document.createElement('button');
      copy.type='button';copy.textContent=pmText('复制代码','Copy code');
      copy.addEventListener('click',async()=>{
        try{await navigator.clipboard.writeText(code.textContent);copy.textContent=pmText('已复制','Copied');}
        catch{copy.textContent=pmText('请手动选择复制','Select and copy manually');}
      });
      fragment.append(pre,copy);
    }else if(/^\s*([-*]|\d+\.)\s+/u.test(line)){
      const pattern=/^\s*([-*]|\d+\.)\s+/u;
      const numbered=/^\s*\d+\./u.test(line);
      const list=document.createElement(numbered?'ol':'ul');
      while(index<lines.length&&pattern.test(lines[index])&&/^\s*\d+\./u.test(lines[index])===numbered){
        const item=document.createElement('li');
        item.append(pmInline(lines[index++].replace(pattern,'')));list.append(item);
      }
      fragment.append(list);index--;
    }else if(line.includes('|')&&/^\s*\|?[\s:|\-]+\|[\s:|\-]+$/u.test(lines[index+1]??'')){
      const table=document.createElement('table');
      const split=row=>row.trim().replace(/^\||\|$/gu,'').split('|').map(field=>field.trim());
      const headings=split(line);
      const head=table.createTHead().insertRow();
      for(const heading of headings){const th=document.createElement('th');th.scope='col';th.append(pmInline(heading));head.append(th);}
      const body=table.createTBody();index+=2;
      while(index<lines.length&&lines[index].includes('|')){
        const row=body.insertRow(), cells=split(lines[index++]);
        headings.forEach((_,i)=>row.insertCell().append(pmInline(cells[i]??'')));
      }
      index--;const scroller=document.createElement('div');scroller.className='pm-rich-table';scroller.tabIndex=0;
      scroller.setAttribute('aria-label',pmText('表格','Table'));scroller.append(table);fragment.append(scroller);
    }else if(line.trim()){
      const heading=/^(#{1,3})\s+(.+)$/u.exec(line);
      const block=document.createElement(heading?'h'+(heading[1].length+2):'p');
      block.append(pmInline(heading?.[2]??line));fragment.append(block);
    }
  }
  return fragment;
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
