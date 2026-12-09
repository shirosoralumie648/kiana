# AF-S3 实施与验收

## 实现

- Work PM v2 通过共享 Fleet 派发签发过 Charter 的工作包，通过共享 Workflow 运行和重放 DAG。Master PM 与受限 Sub-PM 使用同一执行路径。Work 级原生模型请求在派发前预留按模型费率和 token 上限估算的费用。累计支出与承诺额度达到 80% 时锁存预警。[Work 派发](../../../crates/kiana-session/src/work_pm_v2/dispatch.rs) · [Workflow 接入](../../../crates/kiana-session/src/work_pm_v2/workflow_dispatch.rs) · [预算准入](../../../crates/kiana-session/src/work_pm_v2/native_budget.rs)
- PMP 流程覆盖确认目标与 EARS 验收条款、冻结接口和计划修订、执行工作包、审核 Change Request，以及独立验收。目标与预算的变更需要用户决定。批准后计划升版并标记相关事实为 `[STALE]`。独立验收绑定已提交的组合快照和冻结规格。[Work 过程组](../../../crates/kiana-session/src/work_pm_v2/project.rs) · [变更控制](../../../crates/kiana-session/src/work_pm_v2/change_control.rs)
- 启用 Ultra-Work 的 Master PM 可以将竞争假设分送到独立 Worktree，用保留的预算调度只读 Reviewer 对证据交叉质询，并输出结构化决策卡。常规 Work 运行一个方案。Agent 的 Ultra 档位沿用模型推理设置。[Ultra-Work](../../../crates/kiana-session/src/work_pm_v2/ultra_work.rs)
- `kiana-host` 本地 daemon 使用同一 Fleet 提供角色、集群、任务、工作流和 Charter 路由，沿用 bearer 和本地请求验证。Charter 的写域、工具、模式和预算由宿主校验。`/events` 投影 `fleet.tree_updated`、`workflow.node_updated` 和 `charter.issued`。工作流启动请求可显式携带 `work` 并进入受管 Work 路径，响应给出 Work UID 和预算状态。[Daemon 路由](../../../crates/kiana-rpc-print/src/daemon/ide/fleet_api.rs) · [受管 Work 启动入口](../../../crates/kiana-rpc-print/src/daemon/ide/fleet_api/work_governance.rs)
- Desktop Workbench 使用初始 HTTP 快照和实时事件驱动 Fleet 树、角色 Charter 编辑和 Workflow 节点面板。覆盖集群接管、Charter token 上限和拒绝反馈、Workflow 文档编辑、暂停、热插节点与局部重放。界面文字使用 `en` 与 `zh-CN` 字典。[Workbench](../../../desktop/ui/src/ide/LiveWorkbench.tsx) · [Fleet 树](../../../desktop/ui/src/cockpit/FleetTreePanel.tsx) · [Charter](../../../desktop/ui/src/cockpit/RoleCharterEditor.tsx) · [Workflow](../../../desktop/ui/src/cockpit/WorkflowStepsPanel.tsx)

## 覆盖

| 条目 | 验证范围 |
| --- | --- |
| MAW-04 | Worktree 扇出、只读交叉审查、80% 预警、预算拒绝、常规策略回退和 Agent Mode 隔离。 |
| MAW-08 | Work 主控和委派角色使用 Fleet 派发。Work Workflow 从同一 Fleet 获取工作执行结果。 |
| MAW-09 | 冻结写域、Charter 越权拒绝、Sub-PM 上报与用户审批、计划升版、旧事实标记。 |
| MAW-11 | Agent 通过测试 provider 应用精确的单文件修复。Work 测试覆盖竞争方案、决策卡和独立验收。 |
| MAW-12 | 模型请求的七层提示词投影与缓存边界，Desktop 的逐层 token、实时 Charter 查看和编辑，以及品牌扫描。 |

[Work 测试](../../../crates/kiana-session/tests/af_s3_work.rs) · [原生预算准入与 Agent 精确模式](../../../crates/kiana-session/tests/af_s2_session_executor.rs) · [提示词投影](../../../crates/kiana-session/tests/af_s3_context_xray.rs) · [真实 host HTTP 与 WebSocket](../../../crates/kiana-host/tests/http_fleet.py) · [受管 Work HTTP](../../../crates/kiana-host/tests/http_agent_chat.rs) · [Desktop 联动](../../../desktop/ui/tests/live_workbench.test.tsx)

## 验收命令

Cargo 命令使用 `COLORTERM=truecolor CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | 0 | 工作区 Rust 格式检查通过。 |
| `cargo clippy --locked -p kiana-session -p kiana-rpc-print -p kiana-host --all-targets -- -D warnings` | 0 | 三个 crate 的全部目标通过。 |
| 下列 `kiana-session` 定向 nextest | 0 | 45 项通过，406 项由过滤器或原跳过标记排除。运行 ID `fad67e2f-3cab-47cb-b0df-a89117e71b5e`。 |
| `cargo nextest run --locked -p kiana-rpc-print -p kiana-host` | 0 | 381 项通过，26 项按既有配置跳过。两项真实 `kiana-host` loopback 测试通过。运行 ID `5f765e8d-09f4-48c7-9cff-61e3e606123e`。 |
| `(cd desktop/ui && npm run build && npm test && npm run check:branding)` | 0 | 生产构建成功，86 项 Node 测试与 78 项 Vitest 测试通过。品牌扫描命中 0 项。Vite 报告大于 500 kB 的分包。 |
| `python3 scripts/check_desktop_isolation.py` | 0 | Desktop 隔离检查通过。 |
| `python3 scripts/check_i18n_catalog.py` | 0 | 两份语言目录一致。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 阈值与 JSON 约定检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 扫描 2,393 个 Rust 文件，新增红线违规 0 项。 |

`kiana-session` 定向命令覆盖新旧 Fleet、Workflow、Charter 和提示词投影测试。

```bash
cargo nextest run --locked -p kiana-session --lib \
  --test af_s3_work --test af_s3_context_xray --test af_s2_session_executor \
  --test af_s2_fleet --test af_s2_workflow --test pm_v2_role_charter \
  --test role_charter --test cockpit_projection \
  -E 'binary(/^(af_s[23]|pm_v2_role_charter|role_charter|cockpit_projection)/) | test(maw_04)'
```

按架构检查脚本口径，新增 Rust 文件最多 544 行生产代码，最长生产函数 105 行，最多 49 行内联测试。根 `Cargo.toml`、`Cargo.lock`、`.config/arch-ratchet.json` 与 AF-S2 的 `fleet`、`workflow` 源文件的 SHA-256 校验结果与开始时一致。共享工作区的 Git 查询使用只读命令。

## 使用边界

- 受管 Work 是 Work PM v2 的显式入口。`POST /api/v1/workflows/:id/run` 的 `work.strategy` 可设为 `ultra_work`。竞争扇出必须使用 `aggregate: all`、至少两个不同的 `inputs.hypothesis`、各自的 `inputs.falsification` 和签发的只读 Reviewer。普通 Workbench 工作流沿用 Agent 流程。历史 CLI/TUI 的 Work 发起和提交入口位于本切片授权范围之外。
- Desktop 使用 daemon 启动工作区的 Fleet 和 Workflow 投影。独立验收由宿主的 Verifier 对绑定的组合快照结算。Desktop 的 DAG `finished` 表示图执行结束。
- Charter 编辑可用于后续派发。已启动的 Worker 使用派发时验证的 Charter 快照。Work 的预算承诺、计划修订与决策卡依附活动 daemon 进程。节点检查点落盘。重启后的 Worker 保留原来的单代理预算，其所属 Work 的累计治理账本尚无恢复入口。
- MAW-12 的本次验收覆盖 Desktop 与共享模型请求投影。TUI `/context inspect` 未做端到端复验。
