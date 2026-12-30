import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const source = readFileSync(new URL('../extension/src/import_settings.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(
  source.replace(
    "import * as vscode from 'vscode';",
    'const vscode = new Proxy({}, { get: (_, key) => globalThis.__importSettingsVscode[key] });',
  ),
  {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
  },
).outputText;
const { importSettings, parsePreferences, previewValue } = await import(
  'data:text/javascript;base64,' + Buffer.from(compiled).toString('base64')
);

test('JSONC preferences are restricted and quoted comment characters survive', () => {
  const result = parsePreferences(`{
    // secret and unrecognized fields are never returned
    "apiKey": "synthetic-secret", "workbench.colorTheme": "Dark // theme",
    "editor.fontSize": 18, "editor.tabSize": 1000, "editor.insertSpaces": true,
    "editor.minimap.enabled": false, "editor.wordWrap": "on", /* comment */
  }`);
  assert.deepEqual(result.entries, [
    ['workbench.colorTheme', 'Dark // theme'],
    ['editor.fontSize', 18],
    ['editor.insertSpaces', true],
    ['editor.minimap.enabled', false],
    ['editor.wordWrap', 'on'],
  ]);
  assert.equal(result.skipped, 2);
  assert.throws(() => parsePreferences('{"editor.fontSize": 16, /* incomplete'));
  assert.throws(() => parsePreferences('[]'));
});

function harness({ selected = true, confirmed = false, failAt = -1 } = {}) {
  const calls = [];
  const data = new TextEncoder().encode('{"editor.fontSize":18,"apiKey":"synthetic-secret"}');
  globalThis.__importSettingsVscode = {
    ConfigurationTarget: { Global: 1 },
    window: {
      showOpenDialog: async () => (selected ? [{ path: '/synthetic/settings.json' }] : undefined),
      showInformationMessage: async (...args) => {
        calls.push(['info', ...args]);
        return args[1]?.modal && confirmed ? '确认导入' : undefined;
      },
      showErrorMessage: async (message) => calls.push(['error', message]),
    },
    workspace: {
      fs: {
        stat: async () => ({ size: data.length }),
        readFile: async () => data,
      },
      getConfiguration: () => ({
        update: async (...args) => {
          calls.push(['write', ...args]);
          if (calls.filter((entry) => entry[0] === 'write').length === failAt) throw Error('failed');
        },
      }),
    },
  };
  return calls;
}

test('preview escapes invisible and bidirectional controls without changing the value', () => {
  const value = 'dark\u202etheme\u200b';
  const preview = previewValue(value);
  assert.equal(preview, '"dark\\u{202e}theme\\u{200b}"');
  assert.equal(value, 'dark\u202etheme\u200b');
});

test('selection, preview and confirmation gate all writes', async () => {
  let calls = harness({ selected: false });
  await importSettings();
  assert.deepEqual(calls, []);
  calls = harness();
  await importSettings();
  assert.equal(calls.filter((row) => row[0] === 'write').length, 0);
  assert.match(calls[0][2].detail, /editor.fontSize: 18/);
  assert.doesNotMatch(JSON.stringify(calls), /synthetic-secret/);
  calls = harness({ confirmed: true });
  await importSettings();
  assert.deepEqual(
    calls.filter((row) => row[0] === 'write'),
    [['write', 'editor.fontSize', 18, 1]],
  );
  assert.match(calls.at(-1)[1], /已导入 1 项偏好，跳过 1 项/);
  calls = harness({ confirmed: true, failAt: 1 });
  await importSettings();
  assert.match(calls.at(-1)[1], /已保存 0 项/);
});
