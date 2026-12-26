import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const source = readFileSync(new URL('../extension/src/approval_keys.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
}).outputText;
const { ApprovalKeyGuard, APPROVAL_INPUT_DELAY_MS } = await import(
  'data:text/javascript;base64,' + Buffer.from(compiled).toString('base64')
);

test('keystrokes right after a card appears never approve it', () => {
  const guard = new ApprovalKeyGuard();
  guard.show(1000);
  assert.equal(guard.input('y', 1000 + 20, true), 'ignore');
  assert.equal(guard.input('\r', 1000 + 30, true), 'ignore');
  assert.equal(guard.input('y', 1000 + APPROVAL_INPUT_DELAY_MS - 1, true), 'ignore');
});

test('allow needs Y to select and Enter to confirm', () => {
  const guard = new ApprovalKeyGuard();
  guard.show(0);
  const ready = APPROVAL_INPUT_DELAY_MS + 10;
  assert.equal(guard.input('y', ready, true), 'arm');
  assert.equal(guard.input('y', ready + 10, true), 'arm');
  assert.equal(guard.input('\r', ready + 20, true), 'allow');
  // Arming is one-shot: Enter again without Y does nothing.
  assert.equal(guard.input('\r', ready + 30, true), 'ignore');
});

test('pasted strings, multiline text and trailing Enter never approve', () => {
  const guard = new ApprovalKeyGuard();
  guard.show(0);
  const ready = APPROVAL_INPUT_DELAY_MS + 10;
  assert.equal(guard.input('y', ready, true), 'arm');
  assert.equal(guard.input('y1', ready + 10, true), 'ignore');
  assert.equal(guard.input('y\n', ready + 20, true), 'ignore');
  assert.equal(guard.input('\x1b[200~y\x1b[201~', ready + 30, true), 'ignore');
  assert.equal(guard.input('\ry', ready + 40, true), 'ignore');
  // Single Enter still confirms the explicit selection, other keys do not arm.
  assert.equal(guard.input('1', ready + 50, true), 'ignore');
  assert.equal(guard.input('\r', ready + 60, true), 'allow');
});

test('non-reviewable cards and a fresh next card cannot be approved by y', () => {
  const guard = new ApprovalKeyGuard();
  guard.show(0);
  const ready = APPROVAL_INPUT_DELAY_MS + 10;
  assert.equal(guard.input('y', ready, false), 'ignore');
  assert.equal(guard.input('\r', ready + 10, false), 'ignore');
  assert.equal(guard.input('n', ready + 20, true), 'deny');
  // Next card: guard.show resets arming and restarts the cooldown.
  guard.show(ready + 50);
  assert.equal(guard.input('y', ready + 60, true), 'ignore');
  assert.equal(guard.input('y', ready + 500, true), 'arm');
});
