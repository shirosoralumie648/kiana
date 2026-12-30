import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import test from 'node:test';
import vm from 'node:vm';

const root = join(import.meta.dirname, '..');
const paths = {
  cloud: 'cloud/web/pm.js',
  conversation: 'cloud/web/pm-conversation.js',
  desk: 'crates/kiana-server/src/daemon/desk/desk.js',
  team: 'crates/kiana-server/src/daemon/desk/team.js',
  ide: 'ide/extension/media/panel.js',
};
const read = name => readFileSync(join(root, paths[name]), 'utf8');

function bodyAfter(source, start) {
  const open = source.indexOf('{', start);
  assert.notEqual(open, -1, 'handler body exists');
  let depth = 1;
  let quote = null;
  let escaped = false;
  let lineComment = false;
  let blockComment = false;
  for (let i = open + 1; i < source.length; i++) {
    const char = source[i], next = source[i + 1];
    if (lineComment) {
      if (char === '\n') lineComment = false;
      continue;
    }
    if (blockComment) {
      if (char === '*' && next === '/') { blockComment = false; i++; }
      continue;
    }
    if (quote) {
      if (escaped) escaped = false;
      else if (char === '\\') escaped = true;
      else if (char === quote) quote = null;
      continue;
    }
    if (char === '/' && next === '/') { lineComment = true; i++; continue; }
    if (char === '/' && next === '*') { blockComment = true; i++; continue; }
    if (char === "'" || char === '"' || char === '`') quote = char;
    else if (char === '{') depth++;
    else if (char === '}' && --depth === 0) return i;
  }
  assert.fail('handler body is unterminated');
}

function arrow(source, marker, context) {
  const start = source.indexOf(marker);
  assert.notEqual(start, -1, `real handler found: ${marker}`);
  const expressionStart = source.indexOf('=', start) + 1;
  const arrowAt = source.indexOf('=>', expressionStart);
  const close = bodyAfter(source, arrowAt + 2);
  return vm.runInContext(`(${source.slice(expressionStart, close + 1)})`, context);
}

function namedFunction(source, marker, context) {
  const start = source.indexOf(marker);
  assert.notEqual(start, -1, `real function found: ${marker}`);
  const close = bodyAfter(source, start);
  vm.runInContext(`${source.slice(start, close + 1)};`, context);
  return vm.runInContext(marker.match(/function\s+(\w+)/)[1], context);
}

function event(fields = {}) {
  return {
    key: 'Enter', keyCode: 13, isComposing: false, shiftKey: false,
    ctrlKey: false, metaKey: false, defaultPrevented: false,
    preventDefault() { this.defaultPrevented = true; },
    ...fields,
  };
}

function cloudHarness({access = 'read', mobile = false} = {}) {
  const calls = {submits: 0, sends: [], reviews: 0, formPrevented: 0, warnings: []};
  let submit;
  const composer = {requestSubmit() {
    calls.submits++;
    submit({preventDefault() { calls.formPrevented++; }});
  }};
  const sandbox = vm.createContext({
    input: {value: '目标'}, mobile: {matches: mobile}, busy: false, view: null,
    options: {access, project: 'gallery'},
    $: selector => selector === '#composer' ? composer : {},
    send: action => calls.sends.push(action),
    review: () => { calls.reviews++; },
    pmText: text => text, contract: action => action,
    document: {getElementById: () => ({addEventListener() {}})},
    warn: message => calls.warnings.push(message),
    controls() {}, updateProjectControls() {},
    TextEncoder,
  });
  // Share the page's draft initialization with the extracted submit handler.
  vm.runInContext(read('conversation'), sandbox);
  const source = read('cloud');
  namedFunction(source, 'function selectedTime(', sandbox);
  submit = arrow(source, "$('#composer').onsubmit=e=>", sandbox);
  const keydown = arrow(source, 'input.onkeydown=e=>', sandbox);
  return {calls, input: sandbox.input, sandbox, keydown};
}

function deskHarness({coarse = false, model = true, busy = false} = {}) {
  const calls = {requests: 0};
  const sandbox = vm.createContext({
    secret: 'session', view: {pending: null, revision: 7, model: model ? {} : null},
    connection: 1, changePending: busy, localWarning: '',
    input: {value: '目标'}, work: {routeMessage: () => false},
    matchMedia: () => ({matches: coarse}),
    controls() {}, updateBatch() {}, disconnect() {},
    request: async () => { calls.requests++; return {status: 200, ok: true}; },
    refresh: async () => {},
  });
  const source = read('desk');
  namedFunction(source, 'async function change(stop)', sandbox);
  const keydown = arrow(source, 'input.onkeydown = event =>', sandbox);
  return {calls, keydown, sandbox};
}

function teamHarness({coarse = false, model = true, busy = false} = {}) {
  const calls = {clicks: 0, acts: 0, pending: null};
  const input = {value: '目标'};
  const state = {drafts: new Map(), screen: 'member'};
  let send;
  const sendButton = {
    disabled: !model || busy,
    click() {
      if (this.disabled) return;
      calls.clicks++;
      calls.pending = send(input.value);
    },
  };
  const sandbox = vm.createContext({
    s: state,
    thread: () => ({group: 'team', roleId: 'member', configure: false, key: 'thread', turns: busy ? [{}] : []}),
    current: () => model ? {model: {id: 'fixture'}} : null,
    pending: () => busy,
    $: selector => selector === '#member-input' ? input : {},
    sendBtn: sendButton,
    matchMedia: () => ({matches: coarse}),
    warn() {}, render() {},
    act: async () => { calls.acts++; return true; },
  });
  const source = read('team');
  send = namedFunction(source, 'async function send(text)', sandbox);
  const keydown = arrow(source, 'text.onkeydown=e=>', sandbox);
  return {calls, keydown, input, state, send};
}

function ideHarness({candidate = false, mode = 'agent'} = {}) {
  const calls = {picked: 0, submitted: 0, queued: 0, older: 0};
  const prompt = {selectionStart: 0, selectionEnd: 0};
  const context = vm.createContext({
    candidateItems: candidate ? [{}] : [], candidateIndex: 0,
    current: {mode}, historyIndex: -1,
    $: selector => selector === 'prompt' ? prompt : {},
    moveCandidate() {}, pickCandidate() { calls.picked++; }, hideCandidates() {},
    submit() { calls.submitted++; }, submitQueue() { calls.queued++; },
    recallOlder() { calls.older++; }, recallNewer() {}, paintNotice() {},
    localNotice: '',
  });
  const keydown = arrow(read('ide'), "$('prompt').onkeydown = (e) =>", context);
  return {calls, keydown};
}

const guardedCases = [
  ['composition in progress', {isComposing: true, keyCode: 229}, false, 0],
  ['IME confirmation boundary', {isComposing: false, keyCode: 229}, false, 0],
  ['Shift+Enter', {shiftKey: true}, false, 0],
  ['Shift+Enter at IME boundary', {shiftKey: true, keyCode: 229}, false, 0],
  ['ordinary Enter', {}, true, 1],
  ['Ctrl+Enter', {ctrlKey: true}, true, 1],
  ['Meta+Enter', {metaKey: true}, true, 1],
];

test('cloud handler submits once for Enter and preserves composition/shift guards', () => {
  for (const [label, fields, prevented, submits] of guardedCases) {
    const harness = cloudHarness();
    const key = event(fields);
    harness.keydown(key);
    assert.equal(key.defaultPrevented, prevented, label);
    assert.equal(harness.calls.submits, submits, label);
    assert.equal(harness.calls.formPrevented, submits, label);
    assert.equal(harness.calls.sends.length, submits, label);
    assert.equal(harness.calls.reviews, 0, label);
  }
});

test('cloud Enter preserves an unconfirmed draft until the user chooses how to proceed', () => {
  const harness = cloudHarness();
  vm.runInContext('markDraftPending(true)', harness.sandbox);
  harness.keydown(event());
  assert.equal(harness.calls.submits, 1);
  assert.equal(harness.calls.formPrevented, 1);
  assert.match(harness.calls.warnings[0], /上次提交未确认/);
  assert.equal(harness.calls.sends.length, 0);
  assert.equal(harness.calls.reviews, 0);
  assert.equal(harness.input.value, '目标');
});

test('cloud write access asks for confirmation instead of sending directly', () => {
  const harness = cloudHarness({access: 'write'});
  const key = event();
  harness.keydown(key);
  assert.equal(key.defaultPrevented, true);
  assert.equal(harness.calls.submits, 1);
  assert.equal(harness.calls.formPrevented, 1);
  assert.equal(harness.calls.reviews, 1);
  assert.equal(harness.calls.sends.length, 0);
});

test('busy cloud, local desk, and team composers keep their existing guards', () => {
  const cloud = cloudHarness();
  cloud.sandbox.busy = true;
  const cloudEnter = event();
  cloud.keydown(cloudEnter);
  assert.equal(cloudEnter.defaultPrevented, true);
  assert.equal(cloud.calls.submits, 1);
  assert.equal(cloud.calls.sends.length, 0);

  const desk = deskHarness({busy: true});
  const deskEnter = event();
  desk.keydown(deskEnter);
  assert.equal(deskEnter.defaultPrevented, true);
  assert.equal(desk.calls.requests, 0);

  const team = teamHarness({busy: true});
  const teamEnter = event();
  team.keydown(teamEnter);
  assert.equal(teamEnter.defaultPrevented, true);
  assert.equal(team.calls.clicks, 0);
  assert.equal(team.calls.acts, 0);
});

test('cloud touch layout and ArrowUp history keep their existing behavior', () => {
  const touch = cloudHarness({mobile: true});
  const enter = event();
  touch.keydown(enter);
  assert.equal(enter.defaultPrevented, false);
  assert.equal(touch.calls.submits, 0);

  const history = cloudHarness();
  history.input.value = '';
  history.sandbox.view = {conversation: [{role: 'user', text: '上一条'}]};
  const up = event({key: 'ArrowUp'});
  history.keydown(up);
  assert.equal(up.defaultPrevented, true);
  assert.equal(history.input.value, '上一条');
  assert.equal(history.calls.submits, 0);
});

test('local desk reaches the real turn request only for desktop submit keys', () => {
  for (const [label, fields, prevented, requests] of guardedCases) {
    const harness = deskHarness();
    const key = event(fields);
    harness.keydown(key);
    assert.equal(key.defaultPrevented, prevented, label);
    assert.equal(harness.calls.requests, requests, label);
  }
  const touch = deskHarness({coarse: true});
  const enter = event();
  touch.keydown(enter);
  assert.equal(enter.defaultPrevented, false);
  assert.equal(touch.calls.requests, 0);
});

test('local desk with no model keeps the draft and sends no turn', () => {
  const harness = deskHarness({model: false});
  const key = event();
  harness.keydown(key);
  assert.equal(key.defaultPrevented, true);
  assert.equal(harness.calls.requests, 0);
  assert.equal(harness.sandbox.input.value, '目标');
});

test('team chat invokes the real send path once and respects no-model/mobile gates', async () => {
  for (const [label, fields, prevented, clicks, acts] of [
    ...guardedCases.map(([label, fields, prevented, sends]) => [label, fields, prevented, sends, sends]),
  ]) {
    const harness = teamHarness();
    const key = event(fields);
    harness.keydown(key);
    if (harness.calls.pending) await harness.calls.pending;
    assert.equal(key.defaultPrevented, prevented, label);
    assert.equal(harness.calls.clicks, clicks, label);
    assert.equal(harness.calls.acts, acts, label);
  }
  const noModel = teamHarness({model: false});
  const enter = event();
  noModel.keydown(enter);
  assert.equal(enter.defaultPrevented, true);
  assert.equal(noModel.calls.clicks, 0);
  assert.equal(noModel.calls.acts, 0);

  const touch = teamHarness({coarse: true});
  const touchEnter = event();
  touch.keydown(touchEnter);
  assert.equal(touchEnter.defaultPrevented, false);
  assert.equal(touch.calls.clicks, 0);
});

test('IDE real handler keeps candidate selection and queued/shift Enter behavior', () => {
  const candidate = ideHarness({candidate: true});
  const choose = event();
  candidate.keydown(choose);
  assert.equal(choose.defaultPrevented, true);
  assert.equal(candidate.calls.picked, 1);
  assert.equal(candidate.calls.submitted, 0);

  const ime = ideHarness();
  const confirm = event({isComposing: false, keyCode: 229});
  ime.keydown(confirm);
  assert.equal(confirm.defaultPrevented, false);
  assert.equal(ime.calls.submitted, 0);

  const shift = ideHarness();
  const newline = event({shiftKey: true});
  shift.keydown(newline);
  assert.equal(newline.defaultPrevented, false);
  assert.equal(shift.calls.submitted, 0);

  const control = ideHarness();
  control.keydown(event({ctrlKey: true}));
  assert.equal(control.calls.queued, 1);
  const meta = ideHarness();
  meta.keydown(event({metaKey: true}));
  assert.equal(meta.calls.queued, 1);
});
