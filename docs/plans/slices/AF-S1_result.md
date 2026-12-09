# AF-S1 交付与验收

## 实现

- `kiana-resources` 的模式化编译入口生成 7 层 System Prompt。四个互斥模式和共享的 `truth_and_cockpit` 内核由宿主固定。边界之上的工具声明和使用说明以角色可见的工具集为准，边界之下按规格顺序拼装动态上下文。编译结果返回分段顺序、缓存层级与 token 估算，供 Context X-Ray 消费。原构造入口保留兼容行为。
- 角色模板目录按当前工作区信任决定读取 `.kiana/agents/*.md` 和 `.claude/agents/*.md`。每次加载重新扫描 YAML frontmatter 与 Markdown 正文。同名时优先使用 Kiana 模板，坏文件产生文件级诊断，后续加载能看到新增、编辑和删除。
- `kiana-session` 增加结构化 `RoleCharter`，在角色准备时对完整序列化内容应用 400 token 估算硬帽。校验宿主认证的签发人、目标角色和权限包络，并对工具、写域、权限模式和预算逐项检查。Work PM 角色使用对应模式基座。独立验收官的角色配置为只读，Charter 只可引用宿主冻结的验收条目 ID。
- 下游压缩回归使用 W20-S18a 的现行错误文案，继续核对截断摘要留在持久化历史之外、失败时通知扩展，以及不同重试策略的请求次数与事件。
- 隐藏工具编排回归使用现行的未知工具提示，保留模型可见工具列表的断言。`/context` 快照和 Workbench 预算夹具随当前 Unicode 加权估算更新。持久审批回归观察到待审批记录后才模拟宿主退出，保留审批落盘与恢复断言。Hook 和循环保护回归使用当前的结构化状态和停止消息核对执行门控。主题、沙箱与 Work checkpoint 测试断言当前诊断文案和摘要格式。

## 覆盖

- `MAW-09` 覆盖 400 和 401 token 分界、越权写路径和工具、权限提升、超出父级预算、Charter 签发者与目标约束，以及验收官拒绝跳检和其他自由文本覆写。[Charter 测试](../../../crates/kiana-session/tests/role_charter.rs)、[Work PM 角色集成](../../../crates/kiana-session/tests/pm_v2_role_charter.rs)
- `MAW-10` 捕获同一 Agent 连续五轮交给模型适配器的 System Prompt。在模式和可见工具集固定的情况下，测试比较 `DYNAMIC_BOUNDARY` 以上的原始字节及 SHA-256，并核对变化的动态段、七层顺序、分段 token 估算和隐藏工具元数据。Work 角色集成测试还捕获共享子代理运行时的请求。[Prompt 测试](../../../crates/kiana-resources/tests/system_prompt_modes.rs)
- 模板加载回归覆盖仓库四份角色模板、Claude YAML 导入、动态刷新、同名优先级、失效信任、错误隔离和越界符号链接。[模板加载测试](../../../crates/kiana-resources/tests/agent_templates.rs)

## 验收命令

所有 Cargo 命令使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=3`。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-resources -p kiana-session -- --check` | 0 | 两个 crate 格式检查通过。 |
| `cargo clippy --locked -p kiana-resources -p kiana-session --all-targets -- -D warnings` | 0 | 所有目标通过。 |
| `cargo nextest run --locked -p kiana-resources -p kiana-session --test-threads 4` | 100 | 首次全量执行 2,227 项，2,197 项通过，30 项失败，另有 7 项按原标记跳过。全量命令仍未达到退出码 0，定向复核见下文。 |
| `cargo nextest run --locked` 定向复测两个 crate | 0 | 20 个测试二进制中选出的 72 项全部通过，另有 80 项被过滤器排除。覆盖 MAW-09、MAW-10 和首次失败后通过复测的 25 项。运行 ID 为 `6b96e012-b1f6-4a67-ab0c-6e312f22c802`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 工作区两项检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 工作区新增违规 0 项。 |

根目录的 `Cargo.toml`、`Cargo.lock`、`.config/arch-ratchet.json` 及两个切片 crate 的 `Cargo.toml` 在验收前后的 SHA-256 一致。本切片仅在授权路径修改文件，针对工作树的 Git 操作均为只读查询。

### 全量测试剩余失败

最终定向复测使用 `TERM=xterm-256color`、`COLORTERM=truecolor`、`RUST_MIN_STACK=16777216`、`INSTA_UPDATE=no`，取消 `NO_COLOR`。以下 5 项既有记忆测试在相同环境的定向复测中仍失败，涉及此切片之外的记忆合约及实现。复测运行 ID 为 `499d2dfc-ebfe-4e6d-883d-8cf3c2d0d8ef`。

| 测试 | 复测结果 |
| --- | --- |
| `memory_config::tests::{memory_settings_precedence_and_mapping,memory_settings_validation_fails_closed}` | 解析结果的 `auto_extract` 为 `false`，夹具仍比较 `auto_extract: true` 的旧默认配置。 |
| `memory_wiring::tests::memory_trust_gates_project_index_and_recall_but_preserves_user_scope` | 夹具在 checkout 下读取 `MEMORY.md`，当前 `ScopePaths::project_at` 解析到 checkout 外部。 |
| `memory_admin::session_memory_admin_reads_live_audit_and_extraction` | 记忆目录的 owner/layer 绑定与用例加载时的绑定不一致。 |
| `memory_edit::memory_edit_round_trip` | 提交更新后 `updated_at_ms` 变化，用例仍按旧时间戳逐字节比较。 |

## 切片边界

- 写域使用可证明子集关系的仓库相对路径，支持精确路径、末尾 `/**` 子树和 `**`。分段 token 数和 Charter 上限使用仓库的 Unicode 加权估算。
- 默认会话构造接口继续提供兼容格式。显式模式入口和启用的 Work PM v2 角色生成分层 Prompt。此切片提供角色加载、Charter 校验及可提交给共享运行时的角色准备接口。通用 Fleet/Workflow 派发接入与运行时写域及累计金额的消费由 AF-S2/AF-S3 承接，Context X-Ray 可从编译结果读取分段估算数据。
