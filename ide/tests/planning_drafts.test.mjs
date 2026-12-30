import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';

class Element {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.dataset = {};
    this.value = '';
  }
  append(...children) {
    for (const child of children) this.insertBefore(child, null);
  }
  insertBefore(child, before) {
    child.remove();
    const index = before ? this.children.indexOf(before) : this.children.length;
    this.children.splice(index, 0, child);
    child.parent = this;
  }
  remove() {
    if (!this.parent) return;
    this.parent.children.splice(this.parent.children.indexOf(this), 1);
    this.parent = null;
  }
  replaceChildren(...children) {
    for (const child of this.children) child.parent = null;
    this.children = [];
    this.append(...children);
  }
  setAttribute() {}
}

function find(element, predicate) {
  if (predicate(element)) return element;
  for (const child of element.children) {
    const result = find(child, predicate);
    if (result) return result;
  }
}

test('pending cards keep their drafts when other requests change, but not across scopes', () => {
  const roots = Object.fromEntries(
    ['planning', 'todo', 'planning-dialogs'].map((id) => [id, new Element('div')]),
  );
  const script = readFileSync(new URL('../extension/media/planning.js', import.meta.url), 'utf8');
  const render = runInNewContext(script + '\nrenderPlanning', {
    document: { createElement: (tag) => new Element(tag), getElementById: (id) => roots[id] },
  });
  const question = {
    request_id: 'ask',
    method: 'ask_user',
    request: { questions: [{ question: 'Which?', options: [{ label: 'A' }] }] },
  };
  const plan = { request_id: 'plan', method: 'plan_approval', strict: true };
  const state = {
    ready: true,
    mode: 'agent',
    scope: 'one',
    planning: { mode: 'normal', steps: [] },
    dialogs: [question, plan],
  };
  const outgoing = [];
  const post = (action, values) => outgoing.push({ action, ...values });
  render(state, post);
  const [askCard, planCard] = roots['planning-dialogs'].children;
  find(askCard, (item) => item.tag === 'input' && item.type === 'text').value = 'draft answer';
  find(planCard, (item) => item.tag === 'textarea').value = 'draft feedback';
  state.dialogs = [question];
  render(state, post);
  assert.equal(roots['planning-dialogs'].children[0], askCard);
  assert.equal(find(askCard, (item) => item.tag === 'input' && item.type === 'text').value, 'draft answer');
  state.dialogs = [question, plan];
  render(state, post);
  const replacementPlan = roots['planning-dialogs'].children[1];
  find(replacementPlan, (item) => item.tag === 'textarea').value = 'draft feedback';
  state.dialogs = [plan];
  render(state, post);
  assert.equal(roots['planning-dialogs'].children[0], replacementPlan);
  find(replacementPlan, (item) => item.textContent === '继续修改').onclick();
  assert.equal(outgoing.at(-1).feedback, 'draft feedback');
  state.dialogs = [question, plan];
  render(state, post);
  assert.notEqual(roots['planning-dialogs'].children[0], askCard);
  assert.equal(roots['planning-dialogs'].children[1], replacementPlan);
  state.scope = 'two';
  render(state, post);
  assert.notEqual(roots['planning-dialogs'].children[1], replacementPlan);
});
