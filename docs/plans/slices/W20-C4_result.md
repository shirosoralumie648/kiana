# W20-C4 四层记忆同步守卫与多设备边缘兜底

2026-12-03，Node.js 26.12.1，npm 11.20.0。**任务书指定的两条验收命令均退出 `0`。**

实现按主 PRD §6.4、§9.4.2 及云架构的分域、派单与设备主权要求核对。[主 PRD](../../specs/KIANA_MASTER_PRD_v2.md) · [云架构](/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md)

## 实现结果

| 项目 | 实现与验证 |
| --- | --- |
| 四层记忆守卫 | `UserGlobal` 要求载荷的 `user_id` 与已认证账号一致，同一账号的设备可同步。`ProjectShared` 要求仓库指纹在已授权集合中，代码锚点须含仓库相对路径、Git 提交和符号或行哈希。`DeviceLocal` 上云固定返回 `device_local_sync_forbidden`，本地落盘仅允许匹配设备。`EphemeralSession` 上云、落盘均返回 `ephemeral_sync_forbidden`。 |
| 能力卡与选机 | `EnvCapabilityCard` 对顶层和仓库字段应用白名单，拒收敏感样式输入，输出深度冻结的副本。选机先按仓库、GPU、Docker 和在线状态筛选，再按 P2P、匹配仓库的工作树清洁状态、快照时间和设备 ID 排序。较新的离线快照可覆盖同设备较旧的在线快照。选机结果区分没有合格设备与合格设备均离线。 |
| 目标设备离线 | `OfflineTargetCard` 提供 `wake_queue`、`reroute_device` 和 `cloud_container`，容器选项展示币种及估算上下限。目标上线且满足要求时，同一唤醒任务触发派单和推送。改派按确认时的在线设备重新选择。三个分支互斥，同一分支复用幂等键，推送失败后可单独重试推送。 |
| WIP 换机接力 | `parkWorkPatch` 校验来源设备、仓库指纹、基础提交、补丁 SHA-256 格式、密文信封和最多 2 MiB 的实际长度约束。`ResumeChoiceCard` 将接力卡绑定到具体补丁版本与接手端，本地恢复返回加密信封，在线原设备远控返回路由所需的 Work 和设备标识。消费后清理密文，拒绝旧卡、伪造卡、重复消费和已使用信封的重放。 |
| 多端审批 | 请求优先通知最近活跃且聚焦的桌面端。默认等待 20 秒，或检测到锁屏、掉线后立即升级给移动端和 IM。每端只收到一次同一审批的通知。任意在线端以 `decision_seq` 提交，首个有效决定产生面向全端的 `approval_dismissed` 事件及操作端标签，重复或过期提交返回 `cas_conflict`。 |
| 离线急救合并 | `OfflineReconcileCard` 比较 `base_seq` 与远端 `last_seq`，按冲突键列出可快进事件和冲突事件。远端历史有缺口或水位回退时保守标记冲突。卡片提供并入主线、另开 Work、仅留本地三种策略。并入主线要求水位有效并逐项处理冲突，计划携带提交时的预期远端水位。 |

## 接入与验证范围

交付限于 `kiana-cloud/worker/src/memory_sync_guard.ts`、`kiana-cloud/worker/src/edge_fallbacks.ts`、`kiana-cloud/worker/tests/edge_fallbacks.test.ts` 和本报告。使用仓库已有的 Node.js 与 Web API，Git 操作限于读取状态。

此次验收覆盖独立模块、注入的派单与推送适配器以及状态转移。生产入口挂载、跨实例持久化、真实设备唤醒、推送与容器调度属于后续接入。运行时需按账号隔离状态，绑定已认证的设备与 Work 授权，按调度器给出的时间设置审批定时，并在提交合并计划时对远端水位执行原子检查。

能力卡由设备构建公开投影，云端校验字段和可识别的敏感格式。自定义文本中无标记的任意口令仍需由设备在投影时剔除。WIP 云端校验信封结构、长度及重放状态，解密认证、补丁摘要与基础提交复核由接收设备完成。

## 验收记录

```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/edge_fallbacks.test.ts
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `npm test` | 0 | Worker 与 Web 共 22 个测试文件通过，0 个失败。 |
| `node --test worker/tests/edge_fallbacks.test.ts` | 0 | 专项测试文件通过。补充以 `--test-isolation=none` 展开后，23 项通过，0 项失败，0 项跳过。 |

补充检查使用本机缓存的 TypeScript 6.0.3，按仓库 Worker 配置对新增两个模块及其引用执行严格 `noEmit` 类型检查，通过。
