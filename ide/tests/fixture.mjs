// The IDE, Host and command client run with a private HOME, no inherited
// account secrets and a model server bound to loopback only.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { execFileSync, spawn } from 'node:child_process';
import { tmpdir } from 'node:os';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, writeFileSync, rmSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { deflateSync } from 'node:zlib';
import { setTimeout as delay } from 'node:timers/promises';

export const before = 'old\n' + 'keep\n'.repeat(12) + 'again\n';
export const after = 'first changed\n' + 'keep\n'.repeat(12) + 'second changed\n';
export const saved = 'first changed\n' + 'keep\n'.repeat(12) + 'again\n';

// A subscription reply alone does not establish stream health. The heartbeat
// reports the current watermark without consuming the next event sequence.
export function startHostStream(response, seq) {
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  response.write('data: {"kind":"reply"}\n\n');
  const heartbeat = {
    kind: 'event',
    type: 'server.heartbeat',
    seq,
    payload: { last_seq: seq, server_time_ms: Date.now() },
  };
  response.write('data: ' + JSON.stringify(heartbeat) + '\n\n');
}

export async function waitFor(check, message, ms = 18000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const result = await check();
    if (result) return result;
    await delay(90);
  }
  throw Error(message);
}

// Follow each Host's own history. A rejected read must not cause a global
// request counter to serve Beta's tools and final answer to Alpha.
function workspaceReply(messages, tool, call) {
  const users = messages.filter((m) => m.role === 'user');
  const prompt = users[0]?.content;
  const text = Array.isArray(prompt) ? prompt.map((p) => p.text).join('') : prompt;
  const project = /^Write a note for (Alpha|Beta)$/.exec(text)?.[1];
  const results = messages.filter((m) => m.role === 'tool').map((m) => String(m.content));
  const unexpected = (reason) => {
    // Never print raw request messages, tool output, or environment data.
    console.error('Unexpected workspace turn', project ?? 'unknown', reason);
    return { role: 'assistant', content: 'Unexpected workspace turn' };
  };
  if (users.length !== 1 || !project) return unexpected('expected a single project prompt');
  call.project = project;
  if (!results.length) return tool('read', { path: 'note.txt' });
  if (!results[0].includes('again'))
    return unexpected(results[0].includes('authorized Space') ? 'read outside Space' : 'read failed');
  if (results.length === 1) return tool('write', { path: 'note.txt', content: 'from ' + project + '\n' });
  const expected = project === 'Alpha' ? 'Successfully wrote' : 'approval denied by user';
  if (results.length !== 2 || !results[1].includes(expected))
    return unexpected(
      results[1].includes('authorized Space') ? 'write outside Space' : 'wrong write result',
    );
  return { role: 'assistant', content: project + ' finished' };
}

function crc32(buf) {
  let crc = 0xffffffff;
  for (const byte of buf) {
    crc ^= byte;
    for (let k = 0; k < 8; k++) crc = crc & 1 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, crc]);
}

function samplePng() {
  const size = 64;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const raw = Buffer.alloc(size * (1 + size * 3));
  for (let y = 0; y < size; y++) {
    const row = y * (1 + size * 3);
    for (let x = 0; x < size; x++) {
      const off = row + 1 + x * 3;
      raw[off] = (x * 4 + y) & 255;
      raw[off + 1] = (x + y * 3) & 255;
      raw[off + 2] = ((x ^ y) * 7) & 255;
    }
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

export async function fixture(fresh = false, visionScenario = false) {
  // Use short, canonical paths for Electron IPC. macOS runner TMPDIR has
  // a deep per-user prefix and /tmp is a symlink to /private/tmp.
  const base =
    process.platform === 'darwin' ? '/private/tmp' : process.platform === 'linux' ? '/tmp' : tmpdir();
  const home = mkdtempSync(join(base, 'kiana-ide-'));
  const cwd = join(home, 'project with spaces');
  const agent = join(home, 'agent');
  const runtime = join(home, 'runtime');
  for (const path of [cwd, agent, runtime]) mkdirSync(path, { mode: 0o700 });
  const env = {
    PATH: process.platform === 'win32' ? process.env.PATH : '/usr/local/bin:/usr/bin:/bin',
    SHELL: '/bin/bash',
    HOME: home,
    LANG: 'C.UTF-8',
    XDG_CONFIG_HOME: join(home, 'config'),
    XDG_CACHE_HOME: join(home, 'cache'),
    XDG_DATA_HOME: join(home, 'data'),
    XDG_RUNTIME_DIR: runtime,
    XDG_STATE_HOME: join(home, 'state'),
    KIANA_CODING_AGENT_DIR: agent,
    KIANA_CONTINUITY_DIR: join(home, 'continuity'),
    KIANA_CONTINUITY_WORK: '1',
    KIANA_TELEMETRY: '0',
    KIANA_SKIP_VERSION_CHECK: '1',
    KIANA_OFFLINE: fresh ? '0' : '1',
    HTTP_PROXY: 'http://127.0.0.1:1',
    HTTPS_PROXY: 'http://127.0.0.1:1',
    ALL_PROXY: 'http://127.0.0.1:1',
    OTEL_SDK_DISABLED: 'true',
    NO_PROXY: '127.0.0.1,localhost',
    DISPLAY: process.env.DISPLAY || '',
    XAUTHORITY: process.env.XAUTHORITY || '',
  };
  if (process.platform === 'win32')
    Object.assign(env, {
      USERPROFILE: home,
      APPDATA: join(home, 'Roaming'),
      LOCALAPPDATA: join(home, 'Local'),
      TEMP: runtime,
      TMP: runtime,
      SystemRoot: process.env.SystemRoot,
      ComSpec: process.env.ComSpec,
      PATHEXT: process.env.PATHEXT,
      WINDIR: process.env.WINDIR,
      ProgramFiles: process.env.ProgramFiles,
    });
  if (process.platform === 'darwin') env.TMPDIR = runtime + '/';
  const git = (...args) => execFileSync('git', args, { cwd, env, encoding: 'utf8' });
  const file = (name) => join(cwd, name);
  const read = (name) => readFileSync(file(name), 'utf8');
  git('init', '-q');
  writeFileSync(file('note.txt'), before);
  writeFileSync(file('mine.txt'), 'base\n');
  if (visionScenario) writeFileSync(file('pic.png'), samplePng());
  git('add', '.');
  git('-c', 'user.name=Test', '-c', 'user.email=fixture@example.test', 'commit', '-qm', 'baseline');
  writeFileSync(file('mine.txt'), 'personal\n');
  writeFileSync(file('scratch.md'), 'untracked\n');

  const calls = [],
    listings = [],
    visionRequests = [];
  const endpoint = 'local-fixture';
  const key = 'sk-test-only-ide-fixture';
  const workspace = join(home, 'kiana.code-workspace');
  const second = join(home, 'second');
  if (fresh) {
    mkdirSync(second);
    execFileSync('git', ['init', '-q'], { cwd: second, env });
    writeFileSync(join(second, 'note.txt'), before);
    writeFileSync(
      workspace,
      JSON.stringify({
        folders: [
          { name: 'Alpha', path: cwd },
          { name: 'Beta', path: second },
        ],
      }),
    );
  }
  let discoveryGate;
  const provider = createServer(async (req, res) => {
    if (fresh && req.url === '/v1/models') {
      listings.push(req.headers.authorization === 'Bearer ' + key);
      if (discoveryGate) await discoveryGate;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(
        JSON.stringify({
          object: 'list',
          data: [{ id: 'local-chat', object: 'model', context_window: 32768 }],
        }),
      );
      return;
    }
    if (req.method !== 'POST' || req.url !== '/v1/chat/completions') {
      res.writeHead(404);
      res.end();
      return;
    }
    let raw = '';
    for await (const data of req) raw += data;
    const body = JSON.parse(raw);
    const i = visionScenario ? visionRequests.length : calls.length;
    if (!visionScenario)
      calls.push({
        model: body.model,
        route: req.url,
        authenticated: req.headers.authorization === 'Bearer ' + key,
      });
    const tool = (name, args) => ({
      role: 'assistant',
      tool_calls: [
        {
          index: 0,
          type: 'function',
          id: 'call_' + i,
          function: { name, arguments: JSON.stringify(args) },
        },
      ],
    });
    let delta;
    if (visionScenario) {
      const messages = Array.isArray(body.messages) ? body.messages : [];
      const lastUserIdx = messages.reduce((acc, m, idx) => (m.role === 'user' ? idx : acc), -1);
      const tail = messages.slice(lastUserIdx + 1);
      const hasToolAfterUser = tail.some((m) => m.role === 'tool');
      const hasImage = messages.some(
        (m) =>
          Array.isArray(m.content) &&
          m.content.some((p) => p && (p.type === 'image_url' || p.type === 'image')),
      );
      visionRequests.push({
        hasImage,
        raw: JSON.stringify(messages),
        model: body.model,
        authenticated: req.headers.authorization === 'Bearer ' + key,
      });
      const lastUser = lastUserIdx >= 0 ? messages[lastUserIdx] : null;
      const lastUserText = !lastUser
        ? ''
        : typeof lastUser.content === 'string'
          ? lastUser.content
          : Array.isArray(lastUser.content)
            ? lastUser.content
                .filter((p) => p && p.type === 'text')
                .map((p) => p.text || '')
                .join('\n')
            : '';
      // 工具结果里的图片在 openai-completions 里会追加一条带图的 user 消息，
      // 它成为最后一条 user 后不能再把历史里的读图标记当成当前指令，否则会反复
      // 返回同一个 read 调用，被 agent loop 的循环检测判成 StopReason::Error。
      const pendingRead = lastUserText.includes('VISION_E2E_READ_PNG') && !hasToolAfterUser;
      if (pendingRead) {
        delta = tool('read', { path: 'pic.png' });
      } else if (hasImage) {
        delta = { role: 'assistant', content: 'VISION_SAW_IMAGE' };
      } else {
        delta = { role: 'assistant', content: 'VISION_TEXT_OK' };
      }
    } else {
      delta = fresh
        ? workspaceReply(body.messages, tool, calls[i])
        : i === 0
          ? tool('read', { path: 'note.txt' })
          : i === 1
            ? tool('write', { path: 'note.txt', content: after })
            : i === 3
              ? tool('write', { path: 'other.txt', content: 'terminal\n' })
              : {
                  role: 'assistant',
                  content:
                    i === 2
                      ? 'Agent complete <b>plain</b>\n\n## Example\n1. first\n2. second\n\n```rust\n\tlet hello = 1;\n```'
                      : i === 4
                        ? 'Terminal decision recorded'
                        : 'Local Work complete',
                };
    }
    const frame = (delta, finish_reason = null) =>
      'data: ' +
      JSON.stringify({
        id: 'loopback-' + i,
        object: 'chat.completion.chunk',
        created: 1,
        model: visionScenario ? body.model : 'local-chat',
        choices: [{ index: 0, delta, finish_reason }],
      }) +
      '\n\n';
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.end(frame(delta) + frame({}, delta.tool_calls ? 'tool_calls' : 'stop') + 'data: [DONE]\n\n');
  });
  provider.listen(0, '127.0.0.1');
  await once(provider, 'listening');
  const settings = join(agent, 'settings.json');
  if (fresh) writeFileSync(settings, JSON.stringify({ permissions: { mode: 'default' } }));
  else
    writeFileSync(
      settings,
      JSON.stringify({
        defaultProvider: 'local-fixture',
        defaultModel: 'local-chat',
        permissions: { mode: 'default' },
      }),
    );
  if (!fresh)
    writeFileSync(
      join(agent, 'models.json'),
      JSON.stringify({
        schemaVersion: 2,
        providers: {
          'local-fixture': {
            baseUrl: 'http://127.0.0.1:' + provider.address().port + '/v1',
            auth: { kind: 'none' },
            api: 'openai-completions',
            models: {
              'local-chat': {
                mode: 'define',
                contextWindow: 32768,
                maxOutputTokens: 1024,
                ...(visionScenario ? { input: ['text'] } : {}),
              },
              ...(visionScenario
                ? {
                    'local-vision': {
                      mode: 'define',
                      contextWindow: 32768,
                      maxOutputTokens: 1024,
                      input: ['text', 'image'],
                    },
                  }
                : {}),
            },
          },
        },
      }),
    );
  return {
    cwd,
    workspace,
    second,
    listings,
    holdDiscovery() {
      let release;
      discoveryGate = new Promise((resolve) => {
        release = resolve;
      });
      return () => {
        discoveryGate = undefined;
        release();
      };
    },
    key,
    endpoint,
    baseUrl: 'http://127.0.0.1:' + provider.address().port + '/v1',
    home,
    env,
    agent,
    settings,
    file,
    git,
    read,
    calls,
    visionRequests,
    assertMine() {
      assert.equal(read('mine.txt'), 'personal\n');
      assert.equal(read('scratch.md'), 'untracked\n');
      assert.equal(git('show', ':mine.txt'), 'base\n');
      if (!visionScenario)
        assert(
          calls.length > 0 &&
            calls.every((r) => r.model === 'local-chat' && r.route === '/v1/chat/completions'),
        );
    },
    hosts() {
      return readdirSync('/proc')
        .filter((id) => /^\d+$/.test(id))
        .map(Number)
        .filter((pid) => {
          try {
            const args = readFileSync('/proc/' + pid + '/cmdline', 'utf8').split('\0');
            return args[0].endsWith('/kiana-host') && (args.includes(cwd) || args.includes(second));
          } catch {
            return false;
          }
        });
    },
    close() {
      provider.closeAllConnections();
      provider.close();
      rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 250 });
    },
  };
}
export function terminal(f, bin, mode) {
  const script = fileURLToPath(new URL('./terminal.py', import.meta.url));
  const child = spawn('python3', ['-B', script, join(bin, 'kiana'), mode], {
    env: f.env,
    cwd: f.cwd,
    stdio: ['ignore', 'pipe', 'inherit'],
    timeout: 45000,
  });
  let output = '';
  child.stdout.on('data', (data) => {
    output += data;
  });
  return {
    open: () =>
      waitFor(
        () => {
          if (child.exitCode) throw Error('Project terminal failed');
          return output.includes('OPEN');
        },
        'No project terminal card',
        27000,
      ),
    done: () =>
      waitFor(() => {
        if (child.exitCode) throw Error('Project terminal failed');
        return child.exitCode === 0 && output.includes('DONE');
      }, 'Expected terminal result'),
  };
}
