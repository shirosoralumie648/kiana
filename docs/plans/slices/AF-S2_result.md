# AF-S2 实施与验收

## 实现

- **MAW-05** 角色库按内置、用户、工作区的顺序合并。受信工作区中的 Kiana 角色优先于同名 Claude 角色。每次角色读取重新扫描，支持 mtime 不变的更新。Kiana 会话的角色库读取当前工作区信任状态。角色 CRUD 原子写回配置，读入错误按文件报告，独立验收官的指令和只读权限保持锁定。[角色库](../../../crates/kiana-session/src/fleet/registry.rs)
- **MAW-06** Fleet 提供单发和并发扇出、子代理树、回执、消息、带锚点的纠偏、配置修订审批、暂停、继续、取消和 Worktree 交接。派发检查父级权限、`RoleCharter` 和写域冲突。Kiana 执行适配器复用子代理模型循环、父会话 Hook、权限规则和 AF-S1 分层提示词。共享任务板校验依赖图和写域占用。宿主可以启用持久化，使在途代理重新打开后进入暂停状态。[Fleet](../../../crates/kiana-session/src/fleet/mod.rs)、[会话适配器](../../../crates/kiana-session/src/fleet/session_executor.rs)
- **MAW-07** Workflow 加载 YAML 和 JSON，执行 `agent`、`fleet`、`command`、`router`、`human_gate` 和 `loop`。引擎支持暂停下游、人工批注打回、在线图修订，以及从指定节点局部重放。检查点为节点输出保存 SHA-256 地址并原子更新运行清单，重放保留已通过上游节点的检查点。[Workflow](../../../crates/kiana-session/src/workflow/run.rs)、[持久检查点](../../../crates/kiana-durable/src/workflow_checkpoint.rs)

## 覆盖

- 角色测试覆盖内置、用户和项目优先级、全局 Markdown 与 JSON、热新增和同 mtime 修改、Claude 导入与信任撤销、CRUD、验收官锁以及符号链接边界。[MAW-05 测试](../../../crates/kiana-session/tests/af_s2_registry.rs)
- Fleet 测试覆盖 3 个不同模型和角色使用独立 Git Worktree 并行运行、列出代理树、精准纠偏、权限变更审批、交接文件版本、取消保留和清理、共享任务板及持久恢复。Kiana 适配器测试走实际子代理循环和本地测试 provider，检查链接 Worktree 中的授权写入、父权限规则和写域拒绝。[MAW-06 测试](../../../crates/kiana-session/tests/af_s2_fleet.rs)、[会话适配器测试](../../../crates/kiana-session/tests/af_s2_session_executor.rs)
- 六节点工作流用例在 `human_gate` 等待期间插入 reviewer，检查 `graph_revision` 从 1 增至 2。注入 reviewer 失败后重放并检查每个已通过上游阶段的执行次数和 CAS 地址。另有扇出汇聚、命令输出路由、迭代上限、打回与改参数放行、暂停和恢复测试。持久层测试覆盖精确整数、内容去重、并发提交、失效清单和损坏检测。[MAW-07 测试](../../../crates/kiana-session/tests/af_s2_workflow.rs)、[持久层测试](../../../crates/kiana-durable/tests/af_s2_workflow_checkpoint.rs)

## 运行约定

- `AgentSession::fleet` 创建原生 Kiana 执行器。ACP 角色由宿主提供 `FleetExecutor`。原生 `ultra` 请求映射到模型支持的最高推理档，并报告实际生效的档位。原生 shell 要求操作系统沙箱能够执行配置的只读子路径，精确文件写域通过原生文件工具执行。跨进程恢复使用持久化的任务、Worktree、消息和回执，完整会话历史用于同进程继续执行。
- Workflow 在线修订保护已执行节点和在途节点的配置。暂停下游可让当前节点完成，再修改后续节点。恢复时由宿主提交最新图和修订号，运行器校验通过检查点的节点配置、输入和前驱身份。Loop 的内部步骤以所在顶层循环节点为检查点单位。命令的 argv 和执行目录交由宿主授权回调处理。YAML 导出采用保留 JSON 数据值的流式语法。

## 验收命令

所有 Cargo 命令使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt --all --check` | 0 | 工作区格式检查通过。 |
| `cargo clippy --locked -p kiana-durable -p kiana-session --all-targets -- -D warnings` | 0 | 两个 crate 的所有目标通过。 |
| `cargo nextest run --locked -p kiana-durable` | 0 | 全 crate，924 项通过，10 项按原标记跳过。运行 ID 为 `3619f67b-1285-45d8-91db-9fe8eb8830b5`。 |
| `cargo nextest run --locked -p kiana-durable --test af_s2_workflow_checkpoint` | 0 | 4 项通过。运行 ID 为 `f48d475e-8b51-4b9e-b240-11d277649072`。 |
| 下列 `kiana-session` 定向命令 | 0 | 72 项通过，其中包括全部 18 项新增会话集成测试，453 项由过滤器或原跳过标记排除。运行 ID 为 `d1da11fb-67d0-4bdc-8c27-0cf26eca6ba2`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 架构阈值与 JSON 约定检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 新增红线违规为 0。 |

会话定向测试沿用用户指定的 AF-S2 范围。AF-S1 已记录的 5 项 `memory_*` 失败从本次验收排除，未复测。[AF-S1 验收记录](AF-S1_result.md)

```bash
cargo nextest run --locked -p kiana-session --lib \
  --test af_s2_registry --test af_s2_fleet --test af_s2_session_executor --test af_s2_workflow \
  --test background_durable --test continuity_wiring --test subagent_stages \
  --test subagent_work_background --test subagent_work_durable --test subagent_work_graph \
  --test verify_work --test work_d1_task_control --test work_d6_recovery_engine \
  -E '(binary(/af_s2|fleet|workflow|durable/) | test(/fleet|workflow|durable/)) & not (binary(/memory/) | test(/memory_/))'
```

根目录的 `Cargo.toml`、`Cargo.lock`、`.config/arch-ratchet.json` 和两个 crate 的 `Cargo.toml` 与开始时的 SHA-256 相同。共享检出目录的 Git 操作限于只读查询，Worktree 测试在临时 Git 仓库中验证实际工作区操作。

新增生产文件最长 590 行，新增 Rust 函数最长 99 行，内联测试为 0 行。集成测试位于两个 crate 的 `tests/` 目录。
