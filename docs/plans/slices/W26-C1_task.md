# Slice `W26-C1`: `kiana-cloud` 唯一常驻云端主 PM 实时时间线（`seq` 水位多端广播）、移动端审阅/急停服务端状态机与 `wasm32` 云主 PM 桥接层

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W26-C1_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/cloud_pm_timeline.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/src/wasm_pm_bridge.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/tests/cloud_pm_timeline.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W26-C1_result.md`
- **绝对禁止修改**：`worker/src/index.ts`、`worker/src/durable_session.ts`、`worker/src/im_*.ts`、`web/**`、`deploy/**`（避免与并行云端切片 `W26-C2` 冲突，完成后由合拢切片统一接线）；禁止引入任何 npm 依赖；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §9.3–9.5、`/home/ctyun/code/kiana/docs/adr/ADR-W13.md` 与 `/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`。

## 2. 核心设计清单
1. **唯一常驻云端主 PM 实时同步时间线（`worker/src/cloud_pm_timeline.ts`）**：
   - **单调递增 `seq` 水位时间线账本**：按账号维护统一 Home 对话流 + 按 Work 归档侧栏索引（`work_id`、`status`、`device_capsule`、`last_seq`、`unread_approvals`）；支持断线客户端携带 `after_seq` 增量补帧（含水位过期/缺口检测与快照重置提示）；
   - **多端实时订阅广播器（WSS/SSE 传输无关）**：任一端（CLI/Desktop/Mobile PWA/IM）发起事件后，向该账号所有已连接订阅者广播带 `seq` 与设备上下文胶囊（`{ device_id, label, transport: "p2p" | "cloud_relay", repo_fingerprint }`）的事件，保证顺序一致与慢订阅者背压隔离；
   - **移动端审阅与急停/回滚服务端状态机**（补齐 `W20-C6` 遗留的服务端支撑！）：
     - Plan 要点行内批注（按 `work_id` + `point_id` + `revision` 幂等落盘，生成给主 PM 的结构化修改指令）；
     - 结果验收裁决（`accept` / `request_changes`，校验 `acceptance_key` 防止基于过期构建误签收）；
     - **1 秒急停与安全回滚（`emergency_stop` & `rollback`）**：广播 `work_emergency_stopped` 指令至目标执行机与全端、原子切换 Work 为 `halted`、拒绝在未急停或未二次确认令牌（`armed_token`）时执行回滚，并记录完整审计轨迹。
2. **原生 `WebAssembly` 云主 PM 核桥接适配器（`worker/src/wasm_pm_bridge.ts`）**：
   - 定义兼容 Cloudflare Workers 原生 `WebAssembly.Module` 与 Node.js 22+ 原生 `WebAssembly.instantiate`（零 `wasmtime` 嵌套、零 npm 依赖）的云主 PM 核桥接接口（覆盖规范化消息路由、Work 状态机裁决、Budget/CJK Token 估算与四层记忆合规过滤）；
   - 当部署环境已挂载编译好的 `.wasm` 模块时调用 Wasm 导出并校验 ABI 版本，未挂载或初始化失败时平滑降级为纯 TypeScript 确定性实现并上报 `runtime_mode: "wasm32" | "ts_fallback"`（配真实最小手写/内联合法 Wasm 字节码校验单测验证真实 `WebAssembly.instantiate` 路径 100% 跑通！）。
3. **全面集成单测（`worker/tests/cloud_pm_timeline.test.ts`）**：
   - 验证多端 `seq` 单调递增广播与断线 `after_seq` 补帧、Work 侧栏聚合与设备胶囊、Plan 批注/结果验收 `acceptance_key` 防过期误签、急停广播与 `armed_token` 二次确认回滚、以及真实 `WebAssembly.instantiate` 加载 + 降级回退测试！

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/cloud_pm_timeline.test.ts
cd /home/ctyun/code/kiana-cloud && npm test
```
