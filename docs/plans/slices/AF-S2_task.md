# Slice `AF-S2`: Agent 动态角色库、Orca 风格 Worktree 集群原语与运行期可编辑工作流 DAG 引擎

## 上位依据
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §3.1–§3.4、§7（`MAW-05`、`MAW-06`、`MAW-07`）
- 已落地样板：`.kiana/agents/{scout,builder,reviewer,verifier}.md`、`.kiana/workflows/{feature-delivery,bugfix-loop}.yaml`、`.kiana/skills/fleet-orchestration/SKILL.md`
- 前置已完成：`AF-S1`（7 层 KV-Cache System Prompt 架构 + 5 套模式基座 + 双层锁 `RoleCharter`）。

## 精确可写路径（严格边界）
- `crates/kiana-session/src/fleet/**`（新增目录）
- `crates/kiana-session/src/workflow/**`（新增目录）
- `crates/kiana-session/src/lib.rs`（仅新增模块导出）
- `crates/kiana-durable/src/workflow_checkpoint.rs`（新增节点级检查点模块，及 `crates/kiana-durable/src/lib.rs` 导出）
- `docs/plans/slices/AF-S2_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`、`crates/kiana-session/src/work_pm_v2/**`（归 `AF-S3`）、`crates/kiana-resources/**`；严禁执行 git 写命令。

## 核心交付要求
1. **动态可编辑角色库与热重载（`crates/kiana-session/src/fleet/registry.rs`）**：
   - 扫描并三层合并内置 4 默认角色（`scout`/`builder`/`reviewer`/`verifier`）← `~/.kiana/agents/*.{md,json}` ← `.kiana/agents/*.md`（兼容导入 `.claude/agents/*.md`，受 Workspace Trust 门控）；
   - 解析 Markdown YAML Frontmatter（`id`, `display_name`, `harness`, `model`, `thinking`, `isolation`, `permission_mode`, `tools`, `disallowed_tools`, `write_scope`, `skills`, `max_turns`, `max_budget_usd`）与角色正文；
   - 支持运行期热重载（按文件 mtime/hash 刷新或显式 reload）与动态 CRUD 写回，修改后立即对后续 `fleet.spawn` 与空闲代理生效，无需重启会话。
2. **融合 Codex + Claude Code + `stablyai/orca`（MIT）的 Agent Fleet 运行时（`crates/kiana-session/src/fleet/**`）**：
   - 完整实现统一集群原语：
     - `fleet.spawn`：支持单发与 Fan-out 多模型/多角色并行，自动校验权限子集规则（`child ⊆ parent`）、Hook 继承与写域冲突自动强制 `worktree` 隔离；支持挂载 `AF-S1` 的双层锁 `RoleCharter`；
     - `fleet.list` / `fleet.inspect`：返回 Orca 风格层级子代理树（每节点含 `agent_id`, `parent_id`, `role`, `model`, `effective_thinking`, `worktree`, `status`, `current_tool`, `elapsed_ms`, `tokens`, `cost_usd`, `needs_approval`, `agent_revision`）；
     - `fleet.read`：读取结构化四段回执、最新 `ExecCell`、思路卡与 Diff 摘要；
     - `fleet.send` / `fleet.steer`：支持带 `anchors` 的中途精准纠偏，记录审计流并强制最大消息跳数防循环互聊；
     - `fleet.patch`：运行期动态修改模型/思考档位/预算/写域/附加约束，升版 `agent_revision`（放宽权限必过人工审批）；
     - `fleet.handoff`：将 Worktree、上下文与文件版本戳无缝移交给另一角色（如 `builder → reviewer`）；
     - `fleet.pause` / `fleet.resume` / `fleet.cancel`：基于 `CancellationToken` 立即响应并按策略保留或清理 Worktree；
   - 落地共享任务板 `tasks.*`（`create`/`claim`/`update`/`complete`/`list`，支持 `depends_on` 依赖边、环检测/防死锁、单写者写域互斥防重复认领）与有界结构化邮箱。
3. **运行期动态可编辑 Workflow DAG 引擎（`crates/kiana-session/src/workflow/**` + `crates/kiana-durable/src/workflow_checkpoint.rs`）**：
   - 解析并校验 `.kiana/workflows/*.yaml`（与 JSON 双向无损转换，序列化用 `kiana-json`）；
   - 完整支持 6 类节点：`agent`、`fleet`（`fan_out` + `all|first_pass|synthesizer_agent` 汇聚）、`command`（确定性命令零模型成本）、`router`（基于上游退出码/JSON 字段确定性表达式分支）、`human_gate`（批准继续 / 带批注打回上游 / 改参数放行）、`loop`（严格 `max_iterations` 与退出断言）；
   - 落地基于 `kiana-durable/src/workflow_checkpoint.rs` 的节点级持久化检查点与 **Live DAG Patch**：
     - `pause_downstream`：当前运行节点平稳收尾，挂起后续节点；
     - `patch_live`：运行期热插/热删节点、热改节点模型/`ultra`/提示词/写域，严格校验无环与边界后升版 `graph_revision`；
     - `replay_node`：从指定节点局部重跑其受影响子图，**已通过的上游节点通过检查点 CAS 产物复用、零重复执行**。
4. **严格遵守仓库红线**：
   - 保持单线程 `LocalSet` / `!Send` 约定；协议/持久 JSON 使用 `kiana-json`；每个新建文件生产代码 ≤ 600 行、单函数 ≤ 120 行、内联测试 ≤ 150 行（大测试放 `tests/`）。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo clippy -p kiana-durable -p kiana-session --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo nextest run -p kiana-durable -p kiana-session` 全绿，且集成测试完整覆盖：
   - `MAW-05`：热新增/修改 `.kiana/agents/*.md` 与兼容读取 `.claude/agents/*.md`；
   - `MAW-06`：3 异构子代理隔离 Worktree 并发 + `fleet.list/steer/patch/handoff/cancel`；
   - `MAW-07`：6 类节点 YAML 工作流运行、`human_gate` 暂停态 `patch_live` 热插 `reviewer` + 升版 `graph_revision`、人工制造节点失败后 `replay_node` 验证上游已完成节点执行计数仍为 1；
3. `python3 scripts/check_architecture.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
4. 完整实施与测试报告写入 `docs/plans/slices/AF-S2_result.md`。
