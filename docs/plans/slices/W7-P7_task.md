# Slice W7-P7: 非 Rust 并发强化 — `cloud/kiana-worker/` + `web/` 端到端集成验收测试补充（零 Cargo 锁竞争）

## 背景与范围
- 负责目录：`cloud/kiana-worker/` 与 `web/`（**严禁修改任何 Rust 文件、`Cargo.toml`/`Cargo.lock` 或 `desktop/`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**引入 npm 新依赖或运行 `npm install`（使用系统自带 Node 26 原生 TS strip + `node --test`，以及 `desktop/ui/node_modules/.bin/tsc` 进行严格类型检查）。

## 必须完成的任务：补齐端到端全链路集成测试（Cloud Worker ↔ Mobile PWA）
- 审阅现有 `cloud/kiana-worker/src/*` 与 `web/src/*`，并新增至少 2 个端到端联调测试文件（如 `cloud/kiana-worker/tests/e2e_mobile_mesh.test.ts` 与 `web/tests/e2e_worker_flow.test.ts`），验证以下关键产品闭环（如发现边界缺陷可做最小精准修复，同时保持每个生产文件 ≤ 600 行、单函数 ≤ 120 行）：
  1. **`new-api` / `sub2api` 配额与故障切换闭环**：主端点返回 429 / 503 时自动故障切换到备用端点，401/403 不盲切并脱敏返回错误，配额查询正确归一化 `new-api` (`/api/usage/token/`) 与 `sub2api` (`/v1/usage`)；
  2. **零残留临时登录（`--ephemeral`）闭环**：创建临时会话 → 发起对话/设备列表查询 → 登出/过期后确认 Worker 内存与存储层无任何会话/记忆/凭据残留，且遥测被强制静默；
  3. **免 SSH 远控 + Step-Up 防重放 + E2EE 透传闭环**：手机端 PWA 下发需写盘/执行的任务 → `DeviceMeshHub` 强制要求 Step-Up Challenge → 一次性 nonce 批准生效，重放同一 nonce 必须拒绝 → E2EE 密文信封经 Worker 透传字节级无篡改且 Worker 不读取明文；
  4. **四管道遥测脱敏与隐私档位闭环**：默认 `essential` 档位下放行崩溃/性能指标、拦截内容级轨迹，且强制擦除路径/Token/API Key PII；
  5. **移动端 PWA 离线/重连与配置中心 2 层隔离闭环**：便携档案可跨设备同步，本机配置与机器局部记忆严格本地化不外泄。

## 验收命令（必须全部执行并记录真实输出）
```bash
node --test cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit
desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-P7_result.md`。
