# Kiana 代码评审决策与执行基准（2026-11-28）

> 适用分支：`integration-hardening`（基线 `71197c4` 之后的 Wave 1–3 加固批次）
> 状态：已生效（默认裁定）

## 1. 五项架构与安全决策（D-01 ～ D-05）

| 编号 | 议题 | 裁定结论 | 落地位置 |
|---|---|---|---|
| **D-01** | 默认权限模式与 OS 沙箱映射 | `PermissionMode::Default`、`AcceptEdits` 与 `Workspace` 统一启用 `workspace-write` OS 沙箱（仅 `BypassPermissions` / `DontAsk` 可显式关闭）；配置 `permissions` 对象时若省略 `mode`，保留 `PermissionMode::Workspace`（不再退化为 `Default`）。 | Wave 1 `3fa61bb`（`kiana-permissions` / `kiana-session`） |
| **D-02** | WP06-S3 Hook `if` / `once` / 路径匹配语义 | `Bash(cmd:*)` 与 `PowerShell(cmd:*)` 按 `ShellAnalysis` 子命令集合匹配（支持前导空白与 `\t`，复杂/不可信语法回退前缀匹配）；`path_rule_matches` 词法消解 `.`/`..` 并兼容符号链接；补齐 `Read`/`ApplyPatch` 路径 glob 支持；对不支持内容匹配的工具在解析期产出 `hook_if_content_unsupported` 诊断；exit 0/HTTP 2xx 的 JSON `Deny` 统一记为 `HookAuditOutcome::Blocked`（不消费 `once: true`）；每个 Hook 按最新 `updatedInput` 顺序求值 `if`。 | Wave 2 `7062143`（`kiana-hooks`） |
| **D-03** | `kiana-durable` / `kiana-chord` / `kiana-env*` 演进边界 | Wave 1–3 期间**保持现状、不删除/不重构**上述低消费/基础设施 crate；其解耦或归档统一推迟至 Phase 3（进入 WP-D0 领域契约拆分前）另立 ADR 评估。 | 冻结至 Phase 3 |
| **D-04** | 未合入分支处理策略 | 完整合入 `workflow/fix-KIANA-AUDIT-0003`（MCP `tools/list_changed` 刷新代次防竞态）与 `workflow/fix-KIANA-AUDIT-0004`（边界测试直接断言陈旧锚点值）；对 `loop` 分支（`d634ad9` + `c78517c`）按模块逐项审阅并移植仍缺失的有效修复，同时保留 Wave 2 的全部改进。 | Wave 3（待合入） |
| **D-05** | 本地扩展（JS/TS/Native）信任模型 | 当前阶段明确将已加载扩展定位为**宿主全信任代码（full-trust host code）**，安全边界严格依赖项目信任门控（`ProjectTrust` 确认后才加载项目级配置、扩展、命令迁移、内存与 `settings.local.json`）；不宣称扩展运行时提供沙箱隔离。 | Wave 1 `7c2dccc` + 本文档 |

## 2. 执行波次与提交索引

- **Wave 1（安全基线与 UB 消除）**：
  - `fe5ab0e`：移除 `JsBashOperations::exec`、`FooterDataProvider` 与 `ProjectTrust` 适配层中的 `unsafe` UB。
  - `3fa61bb`：落地 D-01 沙箱基线，修复 `ExactCommand`、`PathGlob`、Shell 包装/替换解析、子代理 `apply_patch` 路径伪造、`grep`/`find`/`ls` 路径过滤、`tool_policy` 提示策略与 Web 重定向校验。
  - `7c2dccc`：将 `settings.local.json`/`commands`/`memory` 纳入项目信任门控，移除启动阶段硬编码信任，推迟未信任项目的 `.kiana/commands` 迁移，并接入 Web 重定向实时权限评估。
- **Wave 2（运行时稳定性、WP05 Shell 与 WP06-S3 Hooks）**：
  - `04d604b`：消除 `prepare_request` 重复预 drain、实现每轮 run 重置 `LoopGuard`、补齐熔断/预算/取消路径的合成 `ToolResult` 与 `TurnEnd` 配对、为 `kiana-ai` SSE 接入 `httpIdleTimeoutMs` 空闲读超时（保持关闭 reqwest 内建解压）。
  - `b1df1b6`：修复默认 `Workspace` 沙箱下 `persistCwd` 落位与越界即时重置、脱敏 `ShellSnapshot` 并按 PID 存活安全清理、打通 `shell.maxOutputChars` 预算与 `details.artifact`、补齐 PowerShell 沙箱环境与后台队列 `Queued` 取消/`prune_expired` 路径校验。
  - `7062143`：完整实现 D-02 Hooks 规则与 HTTP URL 主机/回环跳转收紧，并将 `settings_manager` 并发压力测试耗时从 177s 降至 < 4s。
- **Wave 3（CI 门禁、D-04 分支整合、全仓格式与卫生清理）**：
  - 加固 `.github/workflows/gate-check.yml`、`scripts/check_gate_records.py`、`scripts/write_gate_record.py` 与 `.config/nextest.toml`；
  - 合入 `AUDIT-0003`、`AUDIT-0004` 与 `loop` 分支有效修复；
  - 统一清理存量 `cargo fmt --all` 漂移、僵尸 worktree 与非源码大文件追踪。

## 3. 并行 Codex 协作规范（经验沉淀）

1. **三槽位独立 worktree**（`/tmp/kiana-wt-{1,2,3}`）严格按写文件白名单互不重叠切分，禁止 worker 执行任何写 git 命令或修改 `Cargo.lock`。
2. **避免共享 Cargo 锁争抢**：多个 Rust 槽位并行时设置 `CARGO_INCREMENTAL=0`、降低单槽并发（`CARGO_BUILD_JOBS=4`），或由纯脚本/配置槽位与单个 Rust 槽位并行，将全量 L2 宿主机验证（含真实 `bwrap` 与本地 socket）收口到合入后一次性执行。
3. **独立全量 Diff 审阅**：不盲信 worker 摘要，合入前逐行核对完整 `git diff`，并在宿主机复验沙箱内被阻塞的系统调用/网络用例。
