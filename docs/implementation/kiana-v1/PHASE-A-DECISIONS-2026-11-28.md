# 阶段 A（门 A1 + 门 A2）开放问题默认裁定与 6 槽位并行执行基准（2026-11-28）

> 适用范围：阶段 A 全量（**门 A1**：WP06 S4–S12 + WP09 S1–S9；**门 A2**：WP08 / WP10 / WP11 / WP16 / WP17 / WP18）
> 授权依据：用户确认“全部按 WP 规格文档的默认推荐方案自动拍板并写入决策报告，不中断长程流水线”。
> 状态：已生效（长程执行期间所有 Codex 槽位以此为准，不再中途打断）。

---

## 1. WP06 Hooks 全链路（10 项开放问题默认裁定）

| 编号 | 议题 | 生效裁定（按 `WP06-hooks.md` 默认方案） |
|---|---|---|
| WP06-Q1 | `hookTrust` 存储与默认开关 | 存用户 settings 顶层十六进制哈希数组；`hooksRequireApproval` 默认 `false`（旧配置零行为变化）。 |
| WP06-Q2 | `prompt` handler 默认模型 | 使用「会话当前模型」并将实际模型写入审计记录；暂不新增 `hooks.promptModel`。 |
| WP06-Q3 | `SubagentStop` exit 2 最大重跑次数 | 固定上限 **3 次**，通过 `stop_hook_active = true` 防重入。 |
| WP06-Q4 | `Notification` 的 `notification_type` | 实现 `permission_prompt` / `idle_prompt` / `background_task_completed` 三类。 |
| WP06-Q5 | `asyncRewake` 唤醒路径 | 采用「待处理队列（上限 100、按 `(event, tool_use_id, hook_identity)` 去重）+ `<system-reminder>` 注入」，按 `LocalSet` + `spawn_local` + 锁外发送避免自锁。 |
| WP06-Q6 | `allowManagedHooksOnly` 时 `/hooks` 可见性 | 不显示 user/project/local 条目，仅展示 managed 占位说明。 |
| WP06-Q7 | `if` 语法边界 | 按 Wave 2 `7062143`（决策 D-02）与 `WP06-hooks.md`：支持内置工具内容匹配（`Bash`/`PowerShell` 子命令前缀、`Edit`/`Write`/`Read`/`ApplyPatch` 规范化路径 glob），不支持内容匹配的工具在解析期报 `hook_if_content_unsupported` 诊断。 |
| WP06-Q8 | `statusMessage` 暴露面 | 先接入会话事件（`HookStarted`/`HookFinished`）与 TUI 状态区；控制面协议留待 WP21。 |
| WP06-Q9 | `hookTrust` 与 `once` 交互 | `once` hook 批准后执行一次即从运行时移除，其哈希保留在 `hookTrust`（下个会话无需重复审批）。 |
| WP06-Q10 | `http` handler 字段边界 | 按 WP06 规格保持 `if`/`once`/`statusMessage` 面向 command/prompt 为主（兼容已落地的 `http` 行为不破坏既有测试）。 |

---

## 2. WP09 计划模式 / Todo / AskUserQuestion（Q1–Q11 默认裁定）

| 编号 | 议题 | 生效裁定（按 `WP09-plan-todo-ask.md` 推荐方案） |
|---|---|---|
| WP09-Q1 | 模型能否直接写计划文件 | **Host-only**：模型仅通过 `update_plan` 更新步骤，批准后由 host 原子写计划文件；用户通过 `/plan edit` 手动编辑。 |
| WP09-Q2 | `approval.clearContextOnAccept` | v1 接受字段并记为 **no-op**（文档明示），真正上下文清理待 WP14 检查点落地。 |
| WP09-Q3 | 默认跟踪工具 | 统一默认 `update_plan`，`TodoWrite` 作为兼容别名，不按 provider 自动切换。 |
| WP09-Q4 | `blocked` 状态兼容映射 | Kiana 内部四态（`pending`/`in_progress`/`completed`/`blocked`）；对外三态降级时映射为 `pending` + `kianaBlocked: true`。 |
| WP09-Q5 | `AskUserQuestion` 选项上限 | 统一 **2–4** 项。 |
| WP09-Q6 | `plansDirectory` 合法根 | 合法根为 **`workspace_roots ∪ {agent_dir}`**，默认 `<agent_dir>/plans` 天然合法；越界回退 `<agent_dir>/plans` 并报 `planning.plans_directory_outside_workspace`。 |
| WP09-Q7 | `Shift+Tab` 在 `strict` 档的行为 | `approval`/`advisory` 直接退出计划模式；`strict` 档同样受拒并返回 `Plan mode is strict; approve or keep planning`（与 `/plan off` 一致）。 |
| WP09-Q8 | `readOnlyShell` 默认拒绝 `cargo check/test` | 接受默认拒绝（避免执行 build script 写 `target/`），允许用户通过 `planning.readOnlyShell.allow` 显式放行。 |
| WP09-Q9 | `--plan` 在 headless/print 模式 | `--plan` + print/`--print` 自动降级为 `advisory` 并输出一行 warning；交互式沿用 settings 档。 |
| WP09-Q10 | 计划模式对 `web_fetch`/`web_search` | 归类为只读查询动作放行（仍受网络与权限策略约束）。 |
| WP09-Q11 | `AskUserQuestion` 超时 | v1 共用 `planning.approval.ttlSeconds`（默认 600s），后续按反馈拆分。 |

---

## 3. A2 工作包（WP08 / WP10 / WP11 / WP16 / WP17 / WP18）通用裁定原则

1. **规格默认优先**：各 WP 文档中标注“建议 / 本方案采用 / 本文暂按”的推荐项一律作为生效默认值，不在长程阶段中断等待。
2. **依赖与锁文件纪律**：严禁升级外部 crate 版本；仅允许按 WP 规格启用 workspace 已 pin 的既有依赖（如 `sha2.workspace = true`、`insta.workspace = true`），保证 `Cargo.lock` 零意外膨胀。
3. **WP07 + WP10 安全默认对账（`instructions.requireTrust`）**：
   - WP07（11-28 落地）已将未受信项目跳过项目级 `AGENTS.md`/`CLAUDE.md` 固化为安全不变量（见 `kiana-resources/tests/resource_loader.rs:864` 与真实二进制 `product_e2e::untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode`），早于 WP10 文档（11-25 草案中曾暂定 `false`）。
   - 生效裁定：`InstructionsConfig::default().require_trust = true`（未受信项目默认跳过项目指令与子目录指令，保留 user/managed/additional 目录），同时支持显式配置 `"instructions": {"requireTrust": false}` 关闭信任门。
4. **8 槽位无锁争抢流水线（已由 6 槽升级为 8 槽）**：
   - 8 个独立 worktree：`/tmp/kiana-wt-1` ～ `/tmp/kiana-wt-8`；
   - 8 个独立 Cargo Target 目录 `/data/cargo-target-wt1` ～ `wt8`（`CARGO_BUILD_JOBS=6`）+ 宿主 L2 专用 `/data/cargo-target`（`CARGO_BUILD_JOBS=16`）；
   - 槽内只做精确单测试文件编译（`--test <new_test>` / `--lib`），不跑全 crate 50+ 测试二进制链接与全仓 clippy；
   - 每波合入后由编排器统一执行全量 Diff 独立审阅、宿主机 L2 集中验证（含真实 `bwrap` / 本地 socket / `cargo fmt --all --check` / CI 7-crate Clippy）、原子 commit，并定期清理 `/data` 陈旧测试二进制保持 > 80 GiB 余量。
