import {request,describe} from './console-api.js';
import {barChart,dataTable,showState} from './console-components.js';
import {summary} from './console-data-page.js';

const id = value => document.getElementById(value);
const status = id('telemetry-status');
const names = {install:'安装',first_turn:'首次成功',session:'会话',tool:'工具调用',command:'命令',
  provider:'渠道与协议',error:'错误',crash:'崩溃'};
const day = value => new Date(value*86_400_000).toISOString().slice(0,10);
let generation = 0;
function render(report) {
  const totals = new Map();
  for (const row of report.totals) {
    const accum=totals.get(row.event) ?? {samples:0,total:0,durationMs:0};
    for (const key of ['samples','total','durationMs']) accum[key]+=row[key];
    totals.set(row.event,accum);
  }
  const first = totals.get('first_turn'), sessions = totals.get('session'), crashes = totals.get('crash');
  const average = (row,key)=>row?.samples ? (row[key]/row.samples).toFixed(1) : '—';
  summary(id('telemetry-summary'),'全站匿名统计',[
    {label:'安装',value:String(totals.get('install')?.samples ?? 0)},
    {label:'首次成功平均毫秒',value:average(first,'durationMs')},
    {label:'会话平均毫秒 / 轮数',value:average(sessions,'durationMs') + ' / ' + average(sessions,'total')},
    {label:'工具调用',value:String(totals.get('tool')?.total ?? 0)},
    {label:'每千次会话的崩溃数',value:sessions?.samples ? ((crashes?.samples ?? 0)*1000/sessions.samples).toFixed(1) : '—'}
  ]);
  const prior = new Map(report.previousTotals.map(row=>[row.event,row.samples]));
  id('telemetry-trends').replaceChildren(...['install','first_turn','error','crash'].map(key=>{
    const section=document.createElement('section');
    section.className='console-card';
    const title=document.createElement('h2');
    const value=totals.get(key)?.samples ?? 0;
    const previous=prior.get(key) ?? 0;
    title.textContent=names[key]+(previous >= 10 && value >= previous * 3 ? ' · 计数异常增多' : '');
    section.append(title,barChart(names[key],report.totals.filter(row=>row.event===key)
      .map(row=>({label:day(row.day),value:row.samples}))));
    return section;
  }));
  id('telemetry-details').replaceChildren(dataTable('分布和崩溃指纹',['类别','版本','维度','样本','次数','首次观察'],
    report.breakdowns.map(row=>[names[row.event] ?? '其他',row.release==='other'?'其他':row.release,
      row.label==='other'?'其他':String(row.label),String(row.samples),String(row.total),
      row.event==='crash'&&row.newFingerprint?'本期新出现 · '+day(row.firstDay):'—'])));
}
async function load() {
  const current=++generation;
  showState(status,'loading');
  try {
    const report=await request('/api/admin/telemetry',{query:{days:id('telemetry-range').value}});
    if (current!==generation) return;
    id('telemetry-view').hidden=false;
    render(report);
    showState(status,report.totals.length?'ready':'empty',report.totals.length?'':'没有匿名数据。');
  } catch (error) {
    if (current!==generation) return;
    id('telemetry-view').hidden=true;
    showState(status,'error',error.status===404?'页面不存在。':describe(error));
  }
}
id('telemetry-range').addEventListener('change',load);
load();
