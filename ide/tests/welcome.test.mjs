import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('首次上手的第四步可选择本地、最近或远程项目', () => {
  const manifest = new URL('../extension/package.json', import.meta.url);
  const { publisher, name, contributes } = JSON.parse(readFileSync(manifest, 'utf8'));
  const guide = contributes.walkthroughs.find(
    ({ id }) => `${publisher}.${name}#${id}` === 'kiana.kiana#gettingStarted',
  );
  assert.match(guide.description, /每一步都可以跳过/);
  assert.deepEqual(
    guide.steps.map(({ id }) => id),
    ['appearance', 'import', 'model', 'project'],
  );
  const { description, media } = guide.steps[3];
  const lines = description.split('\n');
  for (const link of [
    '[打开文件夹](command:workbench.action.files.openFolder)',
    '[最近项目](command:workbench.action.openRecent)',
    '[克隆仓库](command:git.clone)',
  ]) {
    assert.ok(lines.includes(link), link);
  }
  assert.match(description, /Git 不可用.*打开文件夹/);
  const examples = readFileSync(new URL(media.markdown, manifest), 'utf8');
  assert.equal(examples.match(/^- /gm)?.length, 3);
  assert.match(examples, /任务不会自动发送/);
});
