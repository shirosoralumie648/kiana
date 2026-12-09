# Slice `W20-C4`: `kiana-cloud` Phase 2B — 四层记忆防泄漏守卫（`EnvCapabilityCard`）+ 4 大多设备现实边缘兜底状态机

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C4_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/memory_sync_guard.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/src/edge_fallbacks.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/tests/edge_fallbacks.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C4_result.md`
- **绝对禁止修改**：`worker/src/index.ts`、`worker/src/durable_session.ts`、`worker/src/upstream_gateway.ts`、`worker/src/user_billing.ts`、`worker/src/self_host/**`、`worker/src/hub/**`、`web/**`、`deploy/**`；禁止引入任何 npm 依赖；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §6.4 & §9.4.2 以及 `/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`。

## 2. 核心设计清单
1. **四层记忆云同步守卫与脱敏 `EnvCapabilityCard`（`worker/src/memory_sync_guard.ts`）**：
   - 严格区分并校验 `UserGlobal`（绑 `user_id` 允许全端同步）、`ProjectShared`（绑 `repo_fingerprint` + 代码引用锚点允许授权仓同步）、`DeviceLocal`（**协议层无条件硬拒绝任何原件上云**，返回明确拒绝码 `device_local_sync_forbidden`）、`EphemeralSession`（**硬拒绝落盘/上云**，返回 `ephemeral_sync_forbidden`）；
   - 定义并严格校验脱敏只读 **`EnvCapabilityCard`**（仅白名单允许：`device_id`, `label`, `os`, `arch`, `has_gpu`, `gpu_class`, `has_docker`, `repos: [{ repo_fingerprint, branch, dirty }]`, `p2p_capable`, `online`, `last_seen_ms`；强制拒绝/剥离任何含密钥、内网 IP/代理密码、绝对家目录路径或环境变量明文的输入）；
   - 实现云端主 PM 智能派单选机函数 `selectExecutionDevice(cards, requirements)`（按仓库匹配 + GPU/Docker 能力 + 在线状态 + P2P 优先评分，返回最佳设备或离线原因）。
2. **4 大多设备现实边缘场景状态机（`worker/src/edge_fallbacks.ts`）**：
   - **场景 1 — 目标设备离线/休眠三选一智能卡**：生成结构化 `OfflineTargetCard`（永不吐裸 503），提供三个幂等可执行分支：`wake_queue`（排入唤醒队列，设备上线自动触发派单与推送）、`reroute_device`（从当前在线且满足 `EnvCapabilityCard` 的备选设备中改派）、`cloud_container`（临时按需云容器并明示估算费用区间）；
   - **场景 2 — 换机未提交改动接力（Auto-Park & Resume）**：定义 `WipPatchBundle`（加密密文荷载 + `work_id` + `source_device_id` + `repo_fingerprint` + `base_commit` + `patch_sha256` + `byte_len` 上限校验如 ≤ 2 MiB），支持设备暂停/合盖前 `parkWorkPatch`、另一台电脑接手时生成 `ResumeChoiceCard`（`restore_local_worktree` / `remote_control_origin`）并防重放消费；
   - **场景 3 — 多端审批防轰炸调度器（活跃端静音 + 20s 离座升级 + CAS 消散）**：追踪各在线端最近活跃焦点时间戳；桌面端活跃聚焦时仅推桌面、静音手机/IM；超过 `escalationDelayMs`（默认 `20_000` ms）未响应或桌面锁屏则自动升级推送移动端/IM；任意端以单调 `decision_seq` CAS 批准/拒绝后立即产出广播给全端的 `approval_dismissed` 事件（含操作端标签 `✓ 已在某端批准`），重复或过期决策返回 `cas_conflict`；
   - **场景 4 — 无网离线急救合并卡（`OfflineLocalMode`）**：当设备离线产生本地分支事件后重新联网时，对比远端 `last_seq` 与离线起点 `base_seq`，生成清晰的 `OfflineReconcileCard`（列出可无冲突快进项、冲突项与三选一合并策略：`merge_into_main_timeline` / `fork_as_new_work` / `keep_local_only`）。
3. **全面单测与红队回归（`worker/tests/edge_fallbacks.test.ts`）**：
   - 覆盖 4 层记忆权限与 `DeviceLocal`/`EphemeralSession` 必拒、`EnvCapabilityCard` 密钥/内网明文拒收、智能选机、以及全部 4 大边缘场景的完整状态流转与 CAS 并发竞态。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/edge_fallbacks.test.ts
```
- 完成后将中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C4_result.md`。
