import {test} from 'node:test';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('handoff persistence and session fences on isolated SQLite',()=>{
  execFileSync('python3',[fileURLToPath(new URL('./pm_handoff_sql_test.py',import.meta.url))],{stdio:'pipe'});
});
