# Slice `AF-S3`: Work→Agent 执行链路统一、PMP 变更控制、Ultra-Work 复合策略与 Desktop 集群/DAG/Charter 白盒接线

## 上位依据
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §2.4、§4.1–§4.4、§6、§7（`MAW-04`、`MAW-08`、`MAW-09`、`MAW-11`、`MAW-12`）
- 前置已完成：`AF-S2`（Agent Fleet & Live Workflow DAG）与 `U1-S3`（Desktop 透明驾驶舱）。

## 精确可写路径（严格边界）
- `crates/kiana-session/src/work_pm_v2/**`
- `crates/kiana-host/src/ide/fleet_api.rs`（及 `crates/kiana-host/src/ide/mod.rs` 路由挂载）
- `desktop/ui/src/cockpit/FleetTreePanel.tsx`
- `desktop/ui/src/cockpit/RoleCharterEditor.tsx`
- `desktop/ui/src/cockpit/WorkflowStepsPanel.tsx`
- `desktop/ui/src/i18n/{en,zh-CN}.json`
- `desktop/ui/tests/unit/fleet_workflow_ui.test.ts`
- `docs/plans/slices/AF-S3_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`、`crates/kiana-session/src/fleet/**`、`crates/kiana-session/src/workflow/**`；严禁执行 git 写命令。

## 核心交付要求
1. **Work 模式统一调用 Agent 模式（`crates/kiana-session/src/work_pm_v2/**`）**：
   - 彻底消除 Work 模式内重复的平行子代理执行循环；Master PM 与 Sub-PM 所有调研、编码、多方案探索与审查任务 100% 通过 `AF-S2` 的共享 `fleet.*` 与 `workflow.*` 执行，并挂载 `AF-S1` 的双层锁 `RoleCharter`；
   - 落齐 PMP 五大过程组闭环：
     - 启动（`GoalContract` + EARS 验收条款）→ 规划（`PlanRevision` + 冻结跨模块接口 + 动态签发 `RoleCharter`）→ 执行（Agent Fleet / DAG）→ 监控与**变更控制（Change Request）**：Sub-PM 或 Worker 遇冻结接口不可行时必须提结构化 `ChangeRequest` 报 Master PM（涉及目标/预算则冒泡给用户），审批通过后升版 `PlanRevision` 并标 `[STALE]` → 收尾（交独立只读 Verifier，严守 `Submitted ≠ Accepted`）；
   - 落地 **Work 专属 `Ultra-Work` 复合深度策略**：开启后允许 Master PM 触发多 Worktree 竞争探索（`fleet.spawn` Fan-out）+ 假设证伪 + 独立只读 `reviewer` 交叉质询，并严格受单 Work 总预算硬帽与 80% 预警保护；关闭时回退常规策略；Agent 模式绝不误触发 `Ultra-Work`。
2. **Local Daemon REST & WS 实时接口（`crates/kiana-host/src/ide/fleet_api.rs`）**：
   - `GET/PUT/DELETE /api/v1/agents/:id`：角色库热编辑；
   - `GET /api/v1/fleet/tree`、`POST /api/v1/fleet/{spawn,send,patch,handoff,pause,resume,cancel}`、`GET/POST /api/v1/tasks`；
   - `GET/PUT /api/v1/workflows/:id`、`POST /api/v1/workflows/:id/{run,patch_live,replay_node}`；
   - `GET/PUT /api/v1/charters/:id`（服务端同样过双层锁子集校验，越权返回 `400/403`）；
   - 推送 `/events` 增量事件：`fleet.tree_updated`、`workflow.node_updated`、`charter.issued`。
3. **Desktop 透明驾驶舱三组件（均同步补齐 `en.json` / `zh-CN.json`）**：
   - `FleetTreePanel.tsx`：Orca 风格层级子代理树（单行直显角色、模型、`requested → effective` 档位、当前工具、Worktree、耗时、Token/费用、待审批徽标）与行内操作按钮（Steer / Patch 模型 / Pause / Resume / Cancel / Handoff）；
   - `RoleCharterEditor.tsx`：查看并微调上层 PM 签发的 6 字段 `RoleCharter`（实时展示 Token 计数 ≤ 400 与不可覆盖内核锁说明，展示越权拒绝反馈）；
   - `WorkflowStepsPanel.tsx`：实时展示 Workflow DAG 节点状态、支持 YAML/步骤表单热编辑、暂停下游、`patch_live` 热插节点与 `replay_node` 局部重跑。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo clippy -p kiana-session -p kiana-host --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo nextest run -p kiana-session -p kiana-host` 全绿（覆盖 `MAW-04` Ultra-Work 开关与 80% 预警、`MAW-08` 单一执行链路追踪、`MAW-09` Sub-PM Change Request 与越权 Charter 拦截）；
3. `(cd desktop/ui && npm run build && npm test)` 退出 0；
4. `python3 scripts/check_architecture.py && python3 scripts/check_i18n_catalog.py && python3 scripts/check_desktop_isolation.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
5. 完整验证报告写入 `docs/plans/slices/AF-S3_result.md`。
