import { fixture, waitFor, after, saved, terminal } from './fixture.mjs';
import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import { fork } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { once } from 'node:events';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { Host, asMessage, reviewable } from '../extension/out/host.js';
import { Review } from '../extension/out/review.js';

if (process.argv[2] !== '--isolated') {
  const f = await fixture();
  try {
    const test = fork(fileURLToPath(import.meta.url), ['--isolated', resolve(process.argv[2]), f.cwd], {
      env: f.env,
      cwd: f.cwd,
      stdio: ['ignore', 'inherit', 'inherit', 'ipc'],
    });
    const [status] = await once(test, 'exit');
    assert.equal(status, 0);
    assert.equal(f.git('show', ':note.txt'), saved);
    assert.equal(f.read('note.txt'), saved);
    f.assertMine();
    assert.deepEqual(f.hosts(), []);
    console.log('Host conversation, approval CAS, staged hunk, undo, rejected hunk and shutdown passed');
  } finally {
    f.close();
  }
} else {
  const host = new Host(process.argv[3], process.argv[4]);
  await host.start();
  let view,
    loss = 0;
  const events = [];
  const watch = host.watch(
    undefined,
    async (v) => {
      view = v;
    },
    (e) => events.push(e.type),
    () => loss++,
  );
  try {
    const view0 = await waitFor(() => view, 'Host did not connect');
    const review = new Review(host, () => false);
    const config = await host.settings();
    assert.equal(config.values.editor[2].value, 'default');
    const active = await host.active();
    assert.equal(active.model_id, 'local-chat');
    const model = (await host.models()).find((m) => m.id === 'local-chat');
    assert(model.detail.includes('32768'));
    const base = await review.baseline(view0.session_id);
    assert.equal(base.exclusions.has('mine.txt'), true);
    await host.prompt(view0, 'Please write note.txt');
    const card = await waitFor(
      async () => (await host.approvals(await host.snapshot()))[0],
      'Missing approval',
    );
    assert(reviewable(card));
    assert.equal(JSON.parse(card.args.arguments_json).content, after);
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
    const result = await review.collect(base, log);
    assert.deepEqual(result, { open: 'note.txt', skipped: 0 });
    const selected = () => review.changes.get(result.open);
    assert.equal(selected().hunks.length, 2);
    assert.equal(selected().after, after);
    const act = (what) => review.act(result.open, selected().hunks[0].hunk_id, what);
    await act('accept');
    assert.equal(selected().hunks.length, 1);
    assert.equal(selected().before, saved);
    await act('revert');
    await review.undo();
    assert.equal(selected().after, after);
    await act('revert');
    assert.equal(review.changes.size, 0);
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
    const added = await review.collect(clean, await host.history(second.session_id));
    assert.deepEqual(added, { open: 'other.txt', skipped: 0 });
    const addedHunk = review.changes.get(added.open).hunks[0].hunk_id;
    await review.act(added.open, addedHunk, 'revert');
    assert.equal(existsSync(added.open), false);
    await review.undo();
    assert.equal(readFileSync(added.open, 'utf8'), 'terminal\n');
    // An external save between the review and action must win.
    writeFileSync(added.open, 'external\n');
    await assert.rejects(review.act(added.open, addedHunk, 'accept'), /stale/);
    assert.equal(readFileSync(added.open, 'utf8'), 'external\n');
    assert.equal(review.changes.size, 0);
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
}
