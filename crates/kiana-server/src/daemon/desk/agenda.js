// Private errands are edited locally. Asking the PM to help only prepares a
// new prompt. No calendar text or private IDs go into the prompt field.
'use strict';
function renderAgenda(data, agenda, {body,node,button,input,field,save,status,close,draft,composing}) {
  const {today,items,version,people=[],series=[]} = agenda;
  const change = edit => save('agenda',{action:'agenda',revision:data.revision,version,change:edit});
  const count = items.filter(row=>!row.done).length;
  const headline = node('div',undefined,'fact-title');
  const add = button('新增安排',()=>edit(null));
  headline.append(node('h3','个人待办 · ' + count),add);
  body.append(headline,node('p','工作台日期 ' + today + '。事项保存在本机，不会自动发送提醒。'));
  const form = node('form');
  form.autocomplete = 'off';
  const text = input({type:'text',placeholder:'例如 出发前取票',maxLength:512,required:true});
  const date = input({type:'date',min:'0001-01-01',max:'9999-12-31'});
  const submit = node('button','保存安排','primary');
  const buttons = node('div',undefined,'actions');
  let itemID;
  const cancel = button('取消',()=>{
    form.hidden = true;
    add.hidden = false;
    text.value = date.value = '';
    status();
    add.focus();
  });
  buttons.append(cancel,submit);
  form.append(field('要做的事',text),field('日期，可留空',date),buttons);
  form.hidden = items.length>0;
  cancel.hidden = add.hidden = !form.hidden;
  body.append(form);
  function edit(item) {
    form.hidden = false;
    add.hidden = true;
    cancel.hidden = false;
    itemID = item?.id;
    text.value = item?.text ?? '';
    date.value = item?.due ?? '';
    submit.textContent = item ? '保存更正' : '保存安排';
    status();
    body.scrollTop = 0;
    text.focus({preventScroll:true});
  }
  form.onsubmit = event=>{
    event.preventDefault();
    const value = text.value.trim(), due = date.value || null;
    if (!value || new TextEncoder().encode(value).length>512) return status('事项限 1 至 512 字节的文字。',true);
    const person = itemID ? (items.find(row=>row.id===itemID)?.person ?? null) : null;
    if (items.some(row=>row.id!==itemID && !row.done && row.due===due && row.text===value && (row.person ?? null)===person)) {
      return status('相同日期已有这项待办。',true);
    }
    change({op:itemID ? 'change' : 'add',id:itemID,text:value,due});
  };
  if (count) {
    const note = node('div',undefined,'agenda-hint');
    const ask = button('让管家排优先级',()=>{
      if (composing()) return status('聊天框还有文字，请先处理原来的草稿。',true);
      close();
      draft('我的安排，帮我排一下优先级，先说最紧急的两件。');
    });
    note.append(node('p','用“我的安排”开头提问会将最多 8 项未完成事项发给当前模型。可以先填入草稿再决定是否发送。'),ask);
    body.append(note);
  }
  for (const row of items) {
    const entry = node('div',undefined,'topic agenda-item');
    const when = row.due === today ? '今天' : row.due ?? '日期未定';
    const state = row.done ? '已完成' : (row.due && row.due<today ? '已过期' : '待办');
    const seriesForItem = series.find(value=>value.id===row.id);
    const repeat = seriesForItem?.active ? seriesForItem : null;
    if (repeat) {
      const seconds = Math.abs(repeat.offset), hours = String(Math.floor(seconds/3600)).padStart(2,'0'), minutes = String(Math.floor(seconds%3600/60)).padStart(2,'0');
      entry.append(node('small', '重复待办 · 固定时区 '+(repeat.offset<0?'-':'+')+hours+':'+minutes+'；改期和撤销请用终端预览'));
    }
    const person = people.find(value=>value.id===row.person);
    const label = person ? row.text+' · '+person.hint+' · '+person.name : row.text;
    entry.append(node('small',state+' · '+when),node('p',label));
    const actions = node('div',undefined,'actions');
    function normal() {
      const toggle = button(row.done?'恢复待办':'标为完成',()=>change({op:row.done?'reopen':'done',id:row.id}));
      actions.replaceChildren(toggle,button('更正',()=>edit(row)),button('删除',confirmRemoval,'danger'));
    }
    function confirmRemoval() {
      if (seriesForItem && !seriesForItem.active) status('删除事项会同时删除系列历史；删除前可在终端用 :work agenda repeat show '+row.id+' 查看。');
      actions.replaceChildren(button('取消',()=>{ status(); normal(); }),button('确认删除',()=>change({op:'remove',id:row.id}),'danger'));
    }
    normal();
    entry.append(actions);
    body.append(entry);
  }
}
