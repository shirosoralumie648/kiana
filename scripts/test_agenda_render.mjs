import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const render = vm.runInNewContext(readFileSync(new URL('../crates/kiana-server/src/daemon/desk/agenda.js', import.meta.url), 'utf8') + '\nrenderAgenda');
function renderCase(active) {
  const nodes = [];
  const node = (tag, label) => ({tag, label, children: [], append(...v) { this.children.push(...v); }, replaceChildren(...v) { this.children = v; }});
  const button = (label, click) => { const result = node('button', label); result.click = click; nodes.push(result); return result; };
  const body = node('body');
  let message, sent;
  render({revision: 7}, {today:'2026-04-06', version: 4, items:[{id:1, text:'核账', due:'2026-04-06', done:!active}], series:[{id:1,active,offset:0}]}, {
    body, node, button, input:()=>node('input'), field:()=>node('field'),
    save:(_tab, payload)=>{sent=payload;}, status:value=>{message=value;}, close(){}, draft(){}, composing:()=>false,
  });
  nodes.find(n=>n.label==='删除').click();
  if (!active) assert.match(message, /删除事项会同时删除系列历史.*repeat show 1/);
  nodes.find(n=>n.label==='确认删除').click();
  assert.equal(sent.change.op, 'remove');
  assert.equal(sent.change.id, 1);
  assert.equal(sent.version, 4);
  assert.equal(sent.revision, 7);
}
renderCase(true);
renderCase(false);
