// Owner-only team API operations for local desk tests.
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';

export async function board(web) {
  const r = await web.query('/api/work');
  assert.equal(r.status,200);
  return r.json();
}
export async function act(web,command) {
  const {revision} = await board(web);
  const r = await web.post('work',{revision,command});
  const text = await r.text();
  assert.equal(r.status,200,text);
  return JSON.parse(text).id;
}
export async function wait(web,check) {
  let snap;
  for (let i=0;i<140;i++) {
    snap=await board(web);
    if (check(snap)) return snap;
    await delay(100);
  }
  assert.fail('No transition: '+JSON.stringify({
    problem:snap.diagnostic,states:snap.runs.map(r=>r.stages.map(s=>[s.phase,s.problem])),
    chats:snap.turns.map(t=>[t.state,t.answer]),
  }));
}
