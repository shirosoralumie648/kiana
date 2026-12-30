import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {test} from 'node:test';
import {acceptLabel, ceilingLabel, deviceReady, readinessReason} from '../web/devices.js';

const read = async path => readFile(new URL(`../../${path}`, import.meta.url), 'utf8');

test('设备列表和详情把未就绪设备显示为未就绪并给出固定原因', () => {
  assert.equal(deviceReady({}), true);
  assert.equal(deviceReady({ready:true}), true);
  assert.equal(deviceReady({ready:false}), false);
  assert.equal(readinessReason({ready:true}), null);
  assert.equal(readinessReason({ready:false,readyReason:'模型鉴权失败'}), '模型鉴权失败');
  assert.equal(readinessReason({ready:false,ceiling:{reason:'no_model'}}), '没有可用模型');
  assert.equal(readinessReason({ready:false,ceiling:{reason:'unknown_code'}}), '原因未知');
  assert.equal(acceptLabel({canAccept:true,ready:true}), '可接单');
  assert.equal(acceptLabel({canAccept:false,ready:true}), '不可接单');
  assert.equal(acceptLabel({canAccept:true,ready:false,readyReason:'模型鉴权失败'}), '未就绪');
  assert.equal(ceilingLabel(['docs','gallery']), 'docs、gallery');
  assert.equal(ceilingLabel([]), '未登记');
  assert.equal(ceilingLabel(undefined), '未登记');
});

test('云端和设备端源码固定原因类别、接单前复查与模型跟随都接上了', async () => {
  const reasons = await read('crates/kiana-pm-core/src/reasons.rs');
  for (const label of ['模型鉴权失败','没有可用模型','沙箱启动失败','超时','验收条件无法检查']) {
    assert.ok(reasons.includes(label), `reasons.rs 缺少固定文案：${label}`);
  }
  const domain = await read('cloud/src/domain.rs');
  assert.ok(domain.includes('kiana_pm_core::reasons::is_readiness_reason(reason)'));
  assert.ok(reasons.includes('.filter(|reason| is_readiness_reason(reason))'));
  const devices = await read('cloud/src/service/devices.rs');
  assert.ok(devices.includes('"canAccept":online && ready'));
  assert.ok(devices.includes('kiana_pm_core::reasons::label'));
  const devicesPage = await read('cloud/web/devices.js');
  assert.ok(devicesPage.includes('已登记项目'));
  assert.ok(devicesPage.includes('权限上限'));
  const readiness = await read('crates/kiana-coding-agent/src/executor/readiness.rs');
  assert.ok(readiness.includes('check_auth'));
  assert.ok(readiness.includes('fix_hint'));
  const service = await read('crates/kiana-coding-agent/src/executor/service.rs');
  assert.ok(service.includes('recheck_readiness'));
  assert.ok(service.includes('not_ready_code'));
  const batch = await read('crates/kiana-coding-agent/src/work_cli/batch.rs');
  assert.ok(batch.includes('"--provider"') && batch.includes('"--model"'));
  const daemon = await read('docs/wiki/user/daemon.md');
  assert.ok(daemon.includes('执行者使用 X 模型'));
  assert.ok(!daemon.includes('新增登记后需重启执行者'));
});
