import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const source = readFileSync(new URL('../../.github/workflows/cloud-preview.yml', import.meta.url), 'utf8');

function job(name) {
  const lines = source.split('\n');
  const start = lines.findIndex(line => line === `  ${name}:`);
  assert.notEqual(start, -1, `缺少 ${name} 任务`);
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i++) {
    if (/^  [A-Za-z0-9_-]+:\s*$/.test(lines[i])) { end = i; break; }
  }
  return lines.slice(start, end).join('\n');
}

function guardScript() {
  const lines = job('guard').split('\n');
  const start = lines.findIndex(line => line === '        run: |');
  assert.notEqual(start, -1, 'guard 缺少 run: |');
  const body = [];
  for (const line of lines.slice(start + 1)) {
    if (line && !line.startsWith('          ')) break;
    body.push(line.slice(10));
  }
  return body.join('\n');
}

function runGuard(overrides) {
  const dir = mkdtempSync(join(tmpdir(), 'kiana-preview-guard-'));
  try {
    const output = join(dir, 'output');
    const summary = join(dir, 'summary');
    writeFileSync(output, '');
    writeFileSync(summary, '');
    // 脚本自己写 set -euo pipefail；不把 -u 放到 bash 启动参数，避免系统 bashrc 在 PS1 未定义时报错。
    execFileSync('bash', ['-c', guardScript()], {
      env: {
        PATH: process.env.PATH,
        GITHUB_REPOSITORY: 'kiana/repo',
        HEAD_REPO: 'kiana/repo',
        ACTOR: 'contributor',
        PREVIEW_PROJECT: 'kiana-preview-demo',
        PREVIEW_ACCOUNT_ID: 'a'.repeat(32),
        GITHUB_OUTPUT: output,
        GITHUB_STEP_SUMMARY: summary,
        ...overrides,
      },
    });
    const values = Object.fromEntries(readFileSync(output, 'utf8').split('\n').filter(Boolean)
      .map(line => line.split('=', 2)));
    return {values, summary: readFileSync(summary, 'utf8')};
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
}

test('cloud-preview 用 pull_request 触发而不是 pull_request_target', () => {
  assert.ok(!source.includes('pull_request_target'));
  const onBlock = source.match(/^on:\n(?:  .*\n)+/m)?.[0].trim();
  assert.equal(
    onBlock,
    'on:\n  pull_request:\n    types: [opened, synchronize, reopened, closed]\n'
      + '    # next only compiles. See next.yml.\n    branches-ignore: [next]',
  );
});

test('顶层权限只读并保留按 PR 分组的并发设置', () => {
  assert.match(source, /^permissions:\n  contents: read$/m);
  assert.ok(!/contents:\s*write|write-all/.test(source));
  assert.match(source, /^concurrency:\n  group: cloud-preview-\$\{\{ github\.event\.pull_request\.number \}\}\n  cancel-in-progress: false$/m);
});

test('guard 任务不需要环境或密钥，并输出是否启用和是否允许部署', () => {
  const guard = job('guard');
  assert.match(guard, /^    runs-on: ubuntu-24\.04$/m);
  assert.match(guard, /^    permissions:\n      contents: read$/m);
  assert.ok(!guard.includes('environment:'));
  assert.ok(!guard.includes('secrets.'));
  assert.match(guard, /^    outputs:\n      enabled: \$\{\{ steps\.config\.outputs\.enabled \}\}\n      deployable: \$\{\{ steps\.config\.outputs\.deployable \}\}$/m);
  assert.match(guard, /PREVIEW_PROJECT: \$\{\{ vars\.KIANA_PREVIEW_PROJECT \}\}/);
  assert.match(guard, /PREVIEW_ACCOUNT_ID: \$\{\{ vars\.KIANA_PREVIEW_ACCOUNT_ID \}\}/);
  assert.match(guard, /kiana-preview-\[a-z0-9-\]\+/);
  assert.match(guard, /没配置，未发布预览/);
  assert.match(guard, /GITHUB_STEP_SUMMARY/);
});

test('deploy 只在配置齐全且为同仓库非 Dependabot PR 时运行', () => {
  const deploy = job('deploy');
  assert.match(deploy, /^    needs: guard$/m);
  assert.match(deploy, /^    environment: cloud-preview$/m);
  assert.match(deploy, /^    timeout-minutes: 12$/m);
  assert.match(deploy, /^      WRANGLER_SEND_METRICS: "false"$/m);
  const condition = deploy.match(/^    if: (.+)$/m)?.[1] ?? '';
  assert.ok(condition.includes("needs.guard.outputs.enabled == 'true'"), condition);
  assert.ok(condition.includes("needs.guard.outputs.deployable == 'true'"), condition);
  assert.ok(condition.includes('github.event.pull_request.head.repo.full_name == github.repository'), condition);
  assert.ok(condition.includes("github.actor != 'dependabot[bot]'"), condition);
  assert.equal(source.split('environment: cloud-preview').length - 1, 1);
});

test('deploy 只从 PR 基线运行可信脚本并只提取静态资源', () => {
  const deploy = job('deploy');
  assert.match(deploy, /actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/);
  assert.match(deploy, /actions\/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce/);
  assert.match(deploy, /node-version: "24"/);
  assert.match(deploy, /^          ref: \$\{\{ github\.event\.pull_request\.base\.sha \}\}$/m);
  assert.ok(!deploy.includes('ref: ${{ github.event.pull_request.head.sha }}'));
  assert.match(deploy, /^          persist-credentials: false$/m);
  assert.match(deploy, /npm --prefix cloud ci --ignore-scripts --no-fund --no-audit/);
  assert.match(deploy, /^        if: github\.event\.action != 'closed'$/m);
  assert.match(deploy, /\[\[ "\$HEAD_SHA" =~ \^\[a-f0-9\]\{40\}\$ \]\]/);
  assert.match(deploy, /git fetch --no-tags --depth=1 origin "\$HEAD_SHA"/);
  assert.match(deploy, /node cloud\/scripts\/preview\.mjs stage "\$PR_NUMBER" "\$RUNNER_TEMP\/pages" "\$HEAD_SHA"/);
  assert.match(deploy, /node cloud\/scripts\/preview\.mjs cleanup "\$PR_NUMBER"/);
  assert.match(deploy, /node cloud\/scripts\/preview\.mjs publish "\$PR_NUMBER" "\$RUNNER_TEMP\/pages"/);
  assert.match(deploy, /KIANA_PREVIEW_PROJECT: \$\{\{ vars\.KIANA_PREVIEW_PROJECT \}\}/);
  assert.match(deploy, /CLOUDFLARE_ACCOUNT_ID: \$\{\{ vars\.KIANA_PREVIEW_ACCOUNT_ID \}\}/);
  assert.match(deploy, /CLOUDFLARE_API_TOKEN: \$\{\{ secrets\.KIANA_PREVIEW_TOKEN \}\}/);
});

test('guard 在未配置时成功跳过，fork 和 Dependabot 不部署', {skip: process.platform === 'win32'}, () => {
  const missing = runGuard({PREVIEW_PROJECT: '', PREVIEW_ACCOUNT_ID: ''});
  assert.deepEqual(missing.values, {enabled: 'false', deployable: 'false'});
  assert.match(missing.summary, /没配置，未发布预览/);

  const badProject = runGuard({PREVIEW_PROJECT: 'kiana-prod'});
  assert.equal(badProject.values.enabled, 'false');
  assert.match(badProject.summary, /没配置，未发布预览/);

  const badAccount = runGuard({PREVIEW_ACCOUNT_ID: 'A'.repeat(32)});
  assert.equal(badAccount.values.enabled, 'false');

  const ready = runGuard({});
  assert.deepEqual(ready.values, {enabled: 'true', deployable: 'true'});
  assert.match(ready.summary, /预览配置齐全/);

  const fork = runGuard({HEAD_REPO: 'someone/repo'});
  assert.deepEqual(fork.values, {enabled: 'true', deployable: 'false'});
  assert.match(fork.summary, /不部署预览/);

  const bot = runGuard({ACTOR: 'dependabot[bot]'});
  assert.deepEqual(bot.values, {enabled: 'true', deployable: 'false'});
});
