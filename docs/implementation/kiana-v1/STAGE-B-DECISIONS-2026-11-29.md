# Stage B 架构与开放问题决策记录（2026-11-29）

> 适用范围：Stage B（B-Core：`WP-D0`、`WP-D1`、`WP-D2`、`WP-D3`；B-Hardening：`WP-D4`、`WP13`、`WP20`）。
> 上游规范：`docs/plans/ROADMAP.md` §3/§7/§8、`docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md`、各 WP 计划文档。
> 决策原则：按用户确认授权，对于各计划文档已给出默认推荐且不构成外部发布锁定的开放项，先行按推荐口径落地并归档在此，后续可单点复议。

## 1. WP13（Headless / SDK 契约）开放问题与 R15 裁决

| 编号 | 议题 | 采纳口径 | 依据 |
|---|---|---|---|
| **R15 / Q2** | `result` 对象 schema 宽窄与稳定承诺 | 采用 WP13 §0.3 **窄 schema**（固定 11 键 + 仅 `error_budget` 末尾追加 `budget`），不输出 `duration_ms`/`modelUsage`/`fast_mode_state`/`uuid`/`errors[]`；未来若扩展须作为可选字段追加于末尾，绝不改变现有键序 | WP13 §0.3、审计 :179 |
| **Q1** | `kiana-headless-protocol` 与 `kiana-sdk` 发布策略 | 保持 `publish = false`，作为 workspace 内部叶子 crate 先行稳定接口，待 Gate B / WP21 协议冻结后再独立评估 semver 与 crates.io 发布 | 根 `Cargo.toml` 现有策略 |
| **Q3** | `--mode json` 错误退出码 breaking change | 采纳 WP13 §0.4：JSON 模式下 `is_error == true` 时退出码统一为 `1`（不加 `--legacy-exit-codes`） | WP13 §0.4、AC16 |
| **Q4** | `--json-schema` 输入形式 | 同时支持内联 JSON、`@path` 与文件路径，启动期严格校验（拒绝非对象、非法正则与远程 `$ref`） | WP13 §0.5、AC04/AC28 |
| **Q5** | `StructuredOutput` 重试上限 | 固定 5 次非法调用上限 + 5 轮未调用提醒上限，保证字节级确定性测试 | WP13 §0.5、AC26/AC27 |
| **Q6** | `updatedPermissions` | 协议层解析并容忍，运行期暂忽略；权限规则持久化归 WP04 / D4 统一处理 | WP13 §0.6 |
| **Q7** | `permission_denials` 字段 | 固定 `{tool_name, reason, target}`（与现有 `AgentSessionEvent::PermissionDenied` 一致，不跨层伪造 `tool_use_id`） | WP13 §0.3、AC13 |
| **Q8** | `stream-json` 输入图片块 | 明确拒绝并返回 `Error: stream-json input only supports text content.` + exit 1 | WP13 §0.7、AC40 |
| **Q9** | `-o/--output-last-message` 空内容行为 | 成功轮若无文本且无结构化输出，截断为 0 字节并向 stderr 输出 `Warning: no last agent message; wrote empty content to {path}`；失败轮不修改目标文件 | WP13 §0.8、AC43 |
| **Q10** | MCP 权限工具 e2e（node 前置） | 本机已具备 `node`，正常执行真实 stdio node fixture 验收；若环境缺少 `node` 则显式 skip 并记录原因 | WP13 AC35/AC36 |

## 2. WP-D0..D4（Dynamic Work 演进）边界与落地口径

| 编号 | 议题 | 采纳口径 | 依据 |
|---|---|---|---|
| **D-01** | D0 领域契约模块位置 | 落于 `crates/kiana-session/src/work_d0/`，复用于 `kiana-session` 与 `kiana-durable`，不新增重型中间 crate | `WP-D0-domain-contracts.md` |
| **D-02** | D7 企业扩展边界 | 严格排除模块 24（跨租户转移）、25（全存储 `StorageEpoch`）、28（跨 Work 组合锁/合并）、29（外部 OAuth 账户），仅实现单机单 Work 权威契约 | `00-DYNAMIC-AMENDMENT.md` |
| **D-03** | D5 预算扩展边界 | 默认关闭，不阻塞门 B；D1–D3 以单 Agent (`O0m+C1`) 为主基线，动态委派上限 2 worker 槽位 | `WP-D1` / `WP-D2` |
| **D-04** | 所有持久化与协议 JSON | 全路径强制经 `kiana-json`（`normalize_numbers` + `stringify`），禁止在生产/协议路径使用 `serde_json::to_string`/`to_vec`/`to_writer` | `CLAUDE.md` 硬约束 |
| **D-05** | 并发与取消模型 | 严格维持单线程 `tokio::task::LocalSet`（`!Send` 属刻意设计）并显式传递 `CancellationToken` | `CLAUDE.md` 硬约束 |

## 3. WP20（IDE / Git / Review 集成）口径

| 编号 | 议题 | 采纳口径 | 依据 |
|---|---|---|---|
| **I-01** | `git.attribution.{commit,pr}` 默认值 | 默认 `null`（不自动注入归属行），尊重用户显式配置 | `WP20-integrations.md` |
| **I-02** | 集成工具注册方式 | `ide_diagnostics` / `git_status` / `git_diff` 作为 host `InlineExtension::Named` 扩展工具注册，不修改 `ToolName` 枚举 | `WP20-integrations.md` 边界 |
| **I-03** | 提示词模板安全 | 绝不引入 `!`cmd`` shell 插值；`/commit`、`/pr`、`/security-review` 使用受控有界 `GitRunner` 原生构建提示词 | `WP20-integrations.md` 边界 |
