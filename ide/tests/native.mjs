import { fixture, waitFor, after, before, saved, terminal } from './fixture.mjs';
import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import { fork } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { once } from 'node:events';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { Host, asMessage, displayArgs, reviewable } from '../extension/out/host.js';
import { Review } from '../extension/out/review.js';

if (process.argv[2] !== '--isolated' && process.argv[2] !== '--isolated-vision') {
  const f = await fixture();
  try {
    const test = fork(fileURLToPath(import.meta.url), ['--isolated', resolve(process.argv[2]), f.cwd], {
      env: f.env,
      cwd: f.cwd,
      stdio: ['ignore', 'inherit', 'inherit', 'ipc'],
    });
    const [status] = await once(test, 'exit');
    assert.equal(status, 0);
    assert.equal(f.git('show', ':note.txt'), after);
    assert.equal(f.read('note.txt'), after);
    f.assertMine();
    assert.deepEqual(f.hosts(), []);
    console.log('Host conversation, approval CAS, staged file, undo, rejected hunk and shutdown passed');
  } finally {
    f.close();
  }
  const f2 = await fixture(false, true);
  try {
    const test2 = fork(
      fileURLToPath(import.meta.url),
      ['--isolated-vision', resolve(process.argv[2]), f2.cwd],
      {
        env: f2.env,
        cwd: f2.cwd,
        stdio: ['ignore', 'inherit', 'inherit', 'ipc'],
      },
    );
    let textBackRange;
    test2.on('message', (msg) => {
      if (msg?.type === 'textBackStart') textBackRange = { start: f2.visionRequests.length };
      if (msg?.type === 'textBackEnd' && textBackRange) textBackRange.end = f2.visionRequests.length;
    });
    const [status2] = await once(test2, 'exit');
    assert.equal(status2, 0, 'vision scenario failed');
    assert.equal(f2.git('show', ':note.txt'), before);
    f2.assertMine();
    assert.deepEqual(f2.hosts(), []);
    const vReqs = f2.visionRequests;
    assert(
      vReqs.some((r) => r.hasImage),
      'vision turn must receive image on wire',
    );
    assert(
      vReqs.some(
        (r) =>
          r.hasImage &&
          r.raw.includes('image_url') &&
          /data:image\/[^;]+;base64,[A-Za-z0-9+/=]{100,}/.test(r.raw),
      ),
      'vision turn must carry a non-empty data:image base64 payload on wire',
    );
    assert(
      vReqs.filter((r) => !r.hasImage).length >= 2,
      'text turns must have no images on wire: ' + JSON.stringify(vReqs.map((r) => r.hasImage)),
    );
    assert(
      textBackRange && Number.isInteger(textBackRange.end) && textBackRange.end > textBackRange.start,
      'text-back window was not observed: ' + JSON.stringify(textBackRange),
    );
    const backReqs = vReqs.slice(textBackRange.start, textBackRange.end);
    assert(backReqs.length >= 1, 'expected at least one request after switching back');
    assert(
      backReqs.every((r) => !r.hasImage),
      'switched-back text model requests must carry 0 images: ' +
        JSON.stringify(backReqs.map((r) => r.hasImage)),
    );
    assert(
      backReqs.some((r) => r.raw.includes('当前模型看不到')),
      'switched-back text model requests must include image placeholder text',
    );
    console.log('Session vision switch, image preview and text-only fallback passed');
  } finally {
    f2.close();
  }
} else if (process.argv[2] === '--isolated') {
  const host = new Host(process.argv[3], process.argv[4]);
  await host.start();
  let view,
    loss = 0;
  const events = [];
  let healthy = false;
  const watch = host.watch(
    undefined,
    async (v) => {
      healthy = false;
      view = v;
    },
    (e) => events.push(e.type),
    () => loss++,
    (checking) => {
      healthy = !checking;
    },
  );
  try {
    const view0 = await waitFor(() => healthy && host.ready && view, 'Host stream did not become ready');
    const review = new Review(host, () => false);
    const config = await host.settings();
    assert.equal(config.values.editor[2].value, 'default');
    const active = await host.active();
    assert.equal(active.model_id, 'local-chat');
    const model = (await host.models()).find((m) => m.id === 'local-chat');
    assert(model.detail.includes('32768'));
    const base = await review.baseline(view0.session_id);

    await host.prompt(view0, 'Please write note.txt');
    const card = await waitFor(
      async () => (await host.approvals(await host.snapshot()))[0],
      'Missing approval',
    );
    assert(reviewable(card));
    assert.equal(JSON.parse(displayArgs(card)).content, after);
    // A separate Agent terminal must be able to consume the IDE card with
    // its approval-only rendezvous and cannot answer for other projects.
    const tty = terminal({ env: process.env, cwd: process.cwd() }, process.argv[3], 'approve');
    await tty.open();
    await tty.done();
    await assert.rejects(host.decide(card, false), { code: 'E_CONFLICT' });
    await waitFor(() => events.includes('run.settled'), 'Missing run.settled');
    assert.equal(loss, 0);
    const log = await host.history(view0.session_id);
    assert(log.flatMap(asMessage).at(-1).text.includes('Agent complete'));
    const result = await review.collect(base);
    assert.deepEqual(result, { open: 'note.txt', skipped: 0 });
    assert.equal(review.preexisting['mine.txt'], 'modified');
    const selected = () => review.changes.get(result.open);
    const original = await review.preview(selected());
    assert.equal(original.hunks.length, 2);
    assert.equal(original.after, after);
    await review.act(result.open, original.hunks[1].hunk_id, 'revert');
    assert.equal(readFileSync('note.txt', 'utf8'), saved);
    await review.undo();
    assert.equal(readFileSync('note.txt', 'utf8'), after);
    await review.act(result.open, 'file', 'revert');
    assert.equal(selected().disposition, 'revert');
    await review.undo();
    assert.equal(readFileSync('note.txt', 'utf8'), after);
    const reopened = await review.preview(selected());
    await review.act(result.open, reopened.hunks[1].hunk_id, 'revert');
    // Partial reverts may contain unrelated edits. Stage only after undo
    // restores the complete snapshot, with the host rechecking disk and index.
    await assert.rejects(review.act(result.open, 'file', 'accept', true));
    await review.undo();
    await review.act(result.open, 'file', 'accept', true);
    assert.equal(selected().disposition, 'accept');
    assert.equal(readFileSync('note.txt', 'utf8'), after);
    const second = await host.snapshot();
    const clean = await review.baseline(second.session_id);
    await host.prompt(second, 'Create other.txt');
    const other = await waitFor(
      async () => (await host.approvals(await host.snapshot()))[0],
      'Missing second approval',
    );
    assert(reviewable(other));
    await host.decide(other, true);
    await waitFor(
      () => events.filter((e) => e === 'run.settled').length >= 2,
      'Missing second run.settled',
    );
    const added = await review.collect(clean);
    assert.deepEqual(added, { open: 'other.txt', skipped: 0 });
    await review.act(added.open, 'file', 'revert');
    assert.equal(existsSync(added.open), false);
    await review.undo();
    assert.equal(readFileSync(added.open, 'utf8'), 'terminal\n');
    writeFileSync(added.open, 'external\n');
    await assert.rejects(review.act(added.open, 'file', 'revert'));
    assert.equal(readFileSync(added.open, 'utf8'), 'external\n');
    const beforeRewind = await host.history(second.session_id);
    const checkpoints = await host.rpc('list_checkpoints');
    assert.equal(checkpoints.points.length, 2);
    const earliest = checkpoints.points.at(-1);
    await assert.rejects(
      host.rpc('restore_checkpoint', {
        sessionId: checkpoints.sessionId,
        expectedLeafId: 'stale',
        entryId: earliest.entryId,
        mode: 'conversation',
      }),
      { code: 'E_CONFLICT' },
    );
    const restored = await host.rpc('restore_checkpoint', {
      sessionId: checkpoints.sessionId,
      expectedLeafId: checkpoints.leafId,
      entryId: earliest.entryId,
      mode: 'conversation',
    });
    assert.equal(restored.conversation, true);
    const rewind = await host.rpc('list_checkpoints');
    assert.equal(rewind.canUndo, true);
    await host.rpc('undo_checkpoint', {
      sessionId: rewind.sessionId,
      expectedLeafId: rewind.leafId,
      undoId: rewind.undoId,
    });
    const resumed = await host.history(second.session_id);
    assert.deepEqual(
      resumed.map((item) => item.id),
      beforeRewind.map((item) => item.id),
    );
    const latest = await host.settings();
    if (latest.version !== config.version)
      assert.throws(() => host.save('auto_retry', false, config.version));
    host.save('auto_retry', false, latest.version);
    assert.throws(() => host.save('auto_compaction', false, latest.version));
    const fresh = await host.settings();
    assert.throws(() => host.save('permission_mode', 'bypass', fresh.version));
  } finally {
    await host.stop();
    await watch;
  }
} else {
  const host = new Host(process.argv[3], process.argv[4]);
  await host.start();
  let view;
  const events = [];
  const failures = [];
  let healthy = false;
  const watch = host.watch(
    undefined,
    async (v) => {
      healthy = false;
      view = v;
    },
    (e) => {
      events.push(e.type);
      if (e.type === 'run.failed') failures.push(e);
    },
    () => {},
    (checking) => {
      healthy = !checking;
    },
  );
  const settingsPath = join(process.env.KIANA_CODING_AGENT_DIR, 'settings.json');
  const settingsBefore = readFileSync(settingsPath, 'utf8');
  const sid = () => {
    if (!view) throw Error('Host view not ready');
    return view.session_id;
  };
  const ask = async (text) => {
    const settledBefore = events.filter((t) => t === 'run.settled').length;
    await waitFor(async () => {
      const v = await host.snapshot();
      return !v.active_turn && !v.incomplete;
    }, 'session stayed busy before: ' + text);
    const current = await host.snapshot();
    await host.prompt(current, text);
    await waitFor(
      () => {
        if (failures.length) throw Error('run.failed: ' + JSON.stringify(failures));
        return events.filter((t) => t === 'run.settled').length > settledBefore;
      },
      'turn did not settle: ' + text + ' events=' + JSON.stringify(events),
      45000,
    );
    await waitFor(async () => {
      const v = await host.snapshot();
      return !v.active_turn && !v.incomplete;
    }, 'session stayed busy after: ' + text);
  };
  try {
    await waitFor(() => healthy && host.ready && view, 'Host stream did not become ready');
    const m0 = await host.sessionModel(sid());
    assert.equal(m0.model.id, 'local-chat');
    assert(!m0.model.input.includes('image'));
    assert(m0.visionModels.some((v) => v.id === 'local-vision'));

    await ask('VISION_E2E_READ_PNG 读图');
    await ask('只用文字回答：1+1 等于几');

    const hist = await host.history(sid());
    const toolImage = hist.find(
      (e) =>
        e.message?.role === 'toolResult' &&
        Array.isArray(e.message.content) &&
        e.message.content.some((b) => b?.type === 'image'),
    );
    assert(toolImage, 'expected a toolResult with an image block in history');
    const blockIndex = toolImage.message.content.findIndex((b) => b.type === 'image');
    const preview = await host.imagePreview(sid(), toolImage.entry_id, blockIndex);
    assert.equal(preview.status, 'ok');
    assert(/^data:image\/(png|jpeg);base64,/.test(preview.dataUrl || ''), preview.status);

    const switched = await host.setSessionModel(sid(), 'local-fixture', 'local-vision');
    assert.equal(switched.model.id, 'local-vision');
    await ask('这张图里有什么？');

    const back = await host.setSessionModel(sid(), 'local-fixture', 'local-chat');
    assert.equal(back.model.id, 'local-chat');
    assert.equal((await host.sessionModel(sid())).model.id, 'local-chat');
    process.send?.({ type: 'textBackStart' });
    try {
      await ask('切回文字模型再验证');
    } finally {
      process.send?.({ type: 'textBackEnd' });
    }

    assert.equal(readFileSync(settingsPath, 'utf8'), settingsBefore);
  } finally {
    await host.stop();
    await watch;
  }
}
