# IDE、Git、代码审查与外部集成

## 现状

Kiana 在这一子系统已经有“协议与安全边界完整、产品入口残缺”的骨架：IDE 侧实现了与 Claude Code 兼容的 lockfile 发现、MCP Streamable HTTP `initialize` 和一次性 `ide/contextUpdate`，并完整实现了 `ide/openDiff` 与 `diffAccepted`/`diffRejected` 的等待和路由状态机，但仓库内没有 IDE 插件本体，`openDiff` 也没有任何生产调用点；Git 侧只有分支感知的 footer、`/diff` 工作区审查、私有 checkpoint + `/restore`（受 continuity 控制、默认关闭）以及子代理的 git worktree / Linux CoW-clone 隔离；代码审查侧有内置只读 `reviewer` 子代理和 Work stage 的 `review_findings` → `review.json` 门禁（error 级 finding 会把 Work 置为 Failed），但没有 `/review` 用户命令、范围预设和修复交付；外部集成只有 `/share`（Radius 或私有 gist）、`/bug`、单文件 HTML 导出和 `--serve` 事件 daemon，没有 LSP、GitHub/GitLab、Slack、云任务或桌面端。按下面 37 项子能力统计：✅ 完整 11 项、🟡 部分 2 项、⚪ stub 2 项、❌ 缺失 22 项；本节没有 P0（现有 read/edit/bash/grep 工具闭环已能完成编码任务），最接近 P0 的是“把 git 状态注入模型上下文”和“`/review` 入口”。关键证据集中在 `crates/kiana-coding-agent/src/ide/`（`lockfile.rs`、`protocol.rs`、`startup.rs`）、`crates/kiana-session/src/checkpoint/mod.rs`、`crates/kiana-session/src/subagent/{isolation.rs,stages.rs}`、`crates/kiana-interactive/src/interactive_mode/commands/diff.rs`、`crates/kiana-interactive/src/session_share.rs` 与 `crates/kiana-config/src/settings/`。

## 功能清单

按 IDE、Git、代码审查、外部集成四组排列；Claude Code 与 Codex 两列按公开文档的常见能力概括，标“待确认”的条目未逐项核对官方文档，不作为结论依据。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| IDE 插件本体（VS Code / JetBrains） | 官方 VS Code 扩展与 JetBrains 插件，提供选区/文件上下文、diff、诊断 | 官方 VS Code 扩展；JetBrains 与具体能力待确认 | ❌ 缺失：仓库只有客户端协议，没有插件 | `crates/kiana-coding-agent/src/ide/mod.rs` 仅协议与状态机；`docs/guide/ide.md` 把外部插件列为前置条件 | P1 | L | 先做 VS Code 扩展，复用现有 lockfile 形状与 loopback MCP；JetBrains 后置。插件只负责上下文、诊断、diff 与写回确认，不复制会话逻辑 |
| IDE lockfile 发现与 MCP 握手 | `/ide` 连接管理 + 自动连接；lockfile 形状兼容 | 由 IDE 扩展自动连接（细节待确认） | ✅ 完整 | `ide/lockfile.rs:205 discover_ides`、`:232 cleanup_stale_locks`、`:258 ide_is_connectable`；`ide/startup.rs:111 connect_for_workspace`、`:118 connect_in`；`protocol.rs McpIdeClient::initialize`；`app.rs:872` | P1 | S | 保持；补齐“workspace 不匹配不清理”的测试，并与 `docs/guide/ide.md` 的清理描述对齐 |
| `/ide` 连接管理与状态 | `/ide` 查看/切换连接 | 无独立命令，由扩展侧管理（待确认） | ❌ 缺失 | `kiana-core/src/slash_commands.rs:114 BUILTIN_SLASH_COMMANDS` 无 ide；`kiana-interactive/src/interactive_mode/commands/` 无 `/ide` 分派 | P1 | S | 新增 `/ide [status\|connect\|disconnect\|reconnect]`，输出 lockfile 路径、workspace、协议版本与最后一次上下文更新时间 |
| IDE 配置键（autoConnectIde / autoInstallIdeExtension / diffTool） | 有同名 settings 键 | 扩展自带配置（待确认） | ❌ 缺失 | `kiana-config/src/settings/schema.rs SettingsInput` 无 ide 命名空间；`app.rs:2825 ide_startup_enabled` 只读 `KIANA_IDE`；`ide/startup.rs:76 agent_ide_dir` 只读 `KIANA_IDE_DIR` | P1 | S | 增加 `ide.{autoConnect, autoInstallExtension, lockfileDir, diffTool, contextSharing, diagnostics}` 类型化键；环境变量保留为部署覆盖 |
| 持续上下文共享（打开文件/光标/选区） | 扩展持续推送当前文件、选区、打开文件 | 扩展提供上下文（待确认） | 🟡 部分：结构体与裁剪已实现，只在启动发一次且不带文件 | `ide/protocol.rs IdeContext {open_files, current_file, cursor, selection, trust}` 与 `build_context_update`；`app.rs:872-884` 只构造 `trust` 后 `..Default::default()`；`docs/guide/ide.md` 限制 | P1 | M | 在每轮请求前调用 `send_context_update`，接扩展的 selection/open-files 事件；保留 10 文件/16 KiB 上限并暴露裁剪计数 |
| IDE 诊断（getDiagnostics） | `mcp__ide__getDiagnostics` 工具 | IDE 扩展诊断（待确认） | ❌ 缺失 | `ide/protocol.rs` 无 diagnostics 方法；全仓 `grep getDiagnostics` 无命中（只有 bug report 的 diagnostics） | P1 | M | 新增 `ide_diagnostics` 工具（path、range、severity），按需调用并作为工具结果返回；不要无条件注入系统提示 |
| openDiff 编辑确认 | 编辑在 IDE 显示 diff，用户接受/拒绝 | IDE diff 视图（待确认） | ⚪ stub：协议、broker、超时齐全，无生产调用 | `ide/protocol.rs DiffBroker::{register,open_diff}`；`ide/startup.rs:103 IdeConnection::open_diff`；`docs/guide/ide.md` 明示没有生产调用点 | P1 | M | 在 `edit`/`write`/`apply_patch` 写盘前调用 `open_diff`，拒绝则返回工具错误；保留 300 秒超时与 read-only 直接失败路径 |
| diffAccepted / diffRejected 路由 | 扩展回传 diff 结果 | 待确认 | ⚪ stub：只匹配两个方法，等待端已实现但无生产注册 | `ide/startup.rs:53 route_ide_notification`；`ide/protocol.rs DiffBroker::resolve_accepted/resolve_rejected` | P2 | S | 与 openDiff 一起接线；补 SSE 断线、重复通知、超时后迟到通知的幂等测试 |
| WebSocket IDE 传输 | 扩展连接（传输细节待确认） | 待确认 | ❌ 缺失：lockfile `transport: "ws"` 被直接拒绝 | `ide/startup.rs connect_in` 拒绝 `transport == "ws"`；`docs/guide/ide.md` 限制 | P2 | S | 短期文档明确只支持 HTTP；中期按 MCP Streamable HTTP 规范补 WS，或删除 lockfile 的 ws 分支避免误导 |
| LSP / 语言服务 | 无独立 LSP，依赖 IDE 扩展诊断 | 待确认 | ❌ 缺失 | workspace 各 `Cargo.toml` 无 lsp、lsp-types、tower-lsp 依赖；无语言服务进程管理 | P2 | L | 不自建 LSP；优先通过 IDE 扩展 `getDiagnostics`。需要脱离 IDE 时再做最小 LSP 客户端，先支持 rust-analyzer |
| 模型上下文中的 git 状态 | system prompt 含 git status、branch、recent commits | 环境上下文含 git 信息（待确认） | ❌ 缺失：git 信息只进 UI footer | `kiana-resources/src/system_prompt.rs` 固定段 preamble/tools/rules/docs/addendum/project_context/skills/cwd（builder 约 316 行，cwd 约 452 行只写路径）；`footer_data_provider.rs` 只服务 UI | P1 | S | 新增 git section：branch、dirty 文件摘要（有上限）、最近 N 个 commit、worktree 标记；截断并缓存，不阻塞启动 |
| 分支感知 footer | statusline 由用户脚本显示 branch | TUI 显示 branch（待确认） | ✅ 完整 | `kiana-resources/src/footer_data_provider.rs:78 find_git_paths`、`:586/:606 resolve_git_branch_sync/async_at`，处理 gitdir/commondir、detached 与 500ms debounce | P2 | S | 保持；把同一解析结果复用到 git 状态注入，避免两套 git 读取逻辑 |
| Git 操作工具集（status/diff/log/commit） | 通过 Bash 调 git；无独立 git 工具 | 通过 shell 调 git（待确认） | ❌ 缺失 | `kiana-tools/src/index.rs:160-201` 只注册 read/bash/powershell/edit/write/grep/find/ls；无 git 工具 | P1 | M | bash 已够用；建议补结构化 `git_status`/`git_diff` 与 `/commit` 命令，复用 permissions 的 command 规则，不扩大默认权限 |
| Commit attribution / trailers | 提交与 PR 带 Co-Authored-By 归因 | 参照细节待确认 | ❌ 缺失 | `settings/schema.rs` 无 attribution 键；`checkpoint/mod.rs` 的固定 author 仅用于内部 checkpoint；没有提交路径 | P1 | S | 增加 `git.attribution.{commit,pr,trailer}`；由 `/commit` 与提交工具统一追加；默认由用户确认，不强制 |
| PR 创建与推送（gh / API） | `gh` 工作流、`/install-github-app`、PR 创建/评审 | GitHub 集成创建/评审 PR | ❌ 缺失 | `session_share.rs:594/848` 只用 `gh auth status` 与 `gh gist create`；无 PR API 客户端 | P1 | L | 先做包装 `gh pr create` 的 `/pr`（检测 gh、登录、远端与 base），再做 GitHub App/Actions；token 走环境或凭据存储，不写 settings |
| 合并冲突处理 | 通过工具读取冲突并解决 | 通过 shell 解决（待确认） | ❌ 缺失 | 无冲突检测/解析模块；`isolation.rs` 的 `git apply` 不处理冲突合并 | P2 | M | 提供冲突文件识别（`git diff --name-only --diff-filter=U`）与结构化上下文；不自动改写，交给主代理或用户 |
| `/diff` 工作区审查 | `/diff` 查看工作区改动 | `/diff` 查看工作区改动 | ✅ 完整 | `commands/diff.rs collect_session_diff_with_runner`；`commands/mod.rs:1006-1022`；`slash_commands.rs` diff 条目 | P1 | S | 暴露 baseline 参数（API 已支持，命令只传 path）；支持 per-file 展开与 untracked 摘要；与 `/review` 共用 diff 结果 |
| Checkpoint + `/restore`（rewind） | `/rewind` 回滚代码/对话 | 参照细节待确认 | ✅ 完整，但默认关闭 | `checkpoint/mod.rs:53 MUTATING_TOOL_NAMES`、`:73 ensure_checkpoint_before_tool`；`panel_commands.rs:527 execute_restore`；`sdk.rs:789-792` continuity 开关 | P1 | M | checkpoint 默认开启或首次提示；continuity 改为类型化配置；提供 `/rewind` 别名与“选择某次 checkpoint”能力 |
| 子代理 worktree 隔离 | worktree 隔离（入口细节待确认） | 待确认 | ✅ 完整 | `subagent/isolation.rs:76 IsolationMode::Worktree`、`:118 IsolationBackend::GitWorktree`、`:365 create_workspace`；`git worktree add --detach` | P2 | M | 保持；明确“不自动 seed 父未提交改动”，需要时由调用方 capture_delta/apply_delta |
| 主会话 worktree | 支持 worktree（`--worktree` 类入口，细节待确认） | 待确认 | ❌ 缺失 | `cli/args.rs` 无 `--worktree`；`grep worktree` 只命中 subagent isolation 与 context_files | P2 | M | 新增 `--worktree`/`/worktree`，复用 isolation 的 ownership/sweep；不要把主会话塞进子代理运行时 |
| CoW clone 隔离 | 无公开等价能力（待确认） | 无公开等价能力（待确认） | ✅ 完整（Kiana 独有） | `isolation.rs:118 IsolationBackend::{Reflink,Overlayfs}`、`:365 create_workspace`；baseline/delta 见 `docs/guide/subagents.md:300` | P2 | S | 保持并作为差异化；补文件系统能力探测与“两者都不可用”的清晰错误文案 |
| `/review` / `/code-review` 命令 | `/review` / `/code-review` 分级审查（low…max，`--comment`、`--fix`） | `/review` 预设（未提交/基线/commit/自定义） | 🟡 部分：reviewer 子代理与 Work 门禁已接通，没有用户命令 | `agent_definition/mod.rs:1272,1274` 内置 reviewer；`subagent/stages.rs:281,327 review_findings_from_output/review_path`；`work_stages.rs:274,520`；命令表中无 review | P1 | M | 新增 `/review [--effort …] [--scope …] [--fix]`，复用 reviewer 定义与 findings schema；输出 file:line + severity + summary |
| Review 范围预设 | 按 PR/branch/path/effort 选择范围 | 未提交、base branch、commit、自定义 | ❌ 缺失 | `review_findings` 只有 schema，无范围参数；`commands/diff.rs` 的 baseline API 未从 `/diff` 命令暴露 | P1 | M | 统一 `ReviewScope {uncommitted, base:<ref>, commit:<sha>, path:<glob>}`；由 `/diff` 产出候选文件，范围与 effort 写入 review 记录 |
| Review 交付（severity / inline / fix） | 行内评论、`--fix` | PR 行内评论 / 普通报告 | ❌ 缺失 | `ReviewGateSummary {errors,warnings,info_count,requires_confirmation}` 可序列化，但没有 TUI 渲染或修复入口 | P1 | M | 先做 TUI 分级报告与 `--fix`（把 findings 交给主代理修复），行内评论后置 |
| PR/MR 行内评论 | `/code-review --comment` 发 PR 行内评论 | GitHub PR review comments | ❌ 缺失 | 无 GitHub/GitLab API 客户端；`gh` 只用于 gist | P2 | L | 依赖 PR 集成；先只发 review summary，再逐条 inline；注意不要在日志中暴露 token |
| 评审结果持久化与 Work 门禁 | 无公开等价（会话内报告） | 无公开等价（会话内报告） | ✅ 完整（Kiana 独有） | `stages.rs:37 ReviewGateSummary`、`:281 review_findings_from_output`、`:327 review_path`；`work_stages.rs:274` 立即持久化，`:500-530` error findings 把 Completed 改 Failed | P2 | S | 保持；把 `review.json` 的版本、路径与门禁语义写进公开文档 |
| GitHub Actions / CI 集成 | `/install-github-app`、Actions 中运行 | GitHub 集成（CI 修复待确认） | ❌ 缺失 | 无 GitHub App、Actions 或 CI 状态模块 | P2 | L | 先做 GitHub App 安装与密钥托管、`@kiana` 触发，再考虑 Actions runner |
| @claude / @codex 触发 | issue/PR 中 @claude | @codex | ❌ 缺失 | 无 webhook/触发器模块 | P2 | L | 与 GitHub 集成一起做：事件→任务队列→自托管 runner；审批沿用 PermissionEngine |
| GitLab CI | GitLab CI/CD 集成（待确认） | 待确认 | ❌ 缺失 | 无 GitLab 模块 | P2 | M | 先抽 PR/MR、评论、CI 状态的抽象层，GitLab 作为第二实现；不要写两套 |
| Slack | Slack 集成（@Claude） | 待确认 | ❌ 缺失 | 无 Slack SDK/模块 | P2 | L | 通过 webhook/机器人接入任务创建与通知；先只读通知 |
| Cloud tasks | Claude Code on the web / cloud sessions | Codex cloud | ❌ 缺失 | 只有本地 `--serve` daemon；无远程任务编排 | P2 | L | 以 `--serve` 为远程执行面，加任务队列与沙箱；复用现有会话模型 |
| Desktop app | 有桌面应用 | 待确认 | ❌ 缺失 | 无 GUI crate；只有 TUI 与 HTML 导出 | P2 | L | 不做原生桌面；用 `--serve` + Web 前端，或复用单文件 HTML 导出 |
| `/terminal-setup` | `/terminal-setup` | 无（待确认） | ❌ 缺失 | `BUILTIN_SLASH_COMMANDS` 无 terminal-setup；无 shell 配置写入 | P2 | S | 可选；提供显式 `kiana terminal-setup` 写 shell 集成，默认不自动修改用户配置 |
| `/share` | 无直接等价（导出/链接分享，待确认） | 无直接等价（待确认） | ✅ 完整（Kiana 自有语义） | `session_share.rs:27,594,848`；`settings/mod.rs:2143 get_session_share_destination` | P2 | S | 保持；补脱敏选项（当前确认文案提示未脱敏），把上传目标收进 `integrations` 命名空间 |
| `/bug` | `/bug` 上报 | 无直接等价（待确认） | ✅ 完整 | `kiana-interactive/src/bug_report.rs`、`kiana-resources/src/bug_report.rs` | P2 | S | 保持；上传前预检凭据与路径，继续排除 API key |
| HTML 导出 | `/export` 导出会话（格式待确认） | 待确认 | ✅ 完整（Kiana 独有） | `kiana-export/src/lib.rs`；`args.rs:795` `--export <file> [output]` | P2 | S | 保持；把 `KIANA_PACKAGE_DIR` 缺失时使用内置资产的行为写进文档 |
| `--serve` daemon | 无直接等价（Agent SDK 另计） | app-server/JSON-RPC（待确认） | ✅ 完整 | `args.rs:795-801`；`app.rs:2749-2811`；`docs/guide/daemon.md` | P2 | M | 保持；补协议/端点文档、token 轮换与只读/写入端点分级 |

## 用户现在怎么配置

### 设置文件和作用域

| 作用域 | 路径 | 生效条件 | 与本子系统相关的现有键 |
| --- | --- | --- | --- |
| 用户（全局） | `~/.kiana/agent/settings.json`；`KIANA_CODING_AGENT_DIR` 可改目录 | 总是读取 | `sessionShareDestination`、`defaultProjectTrust`、`externalEditor`、`terminal`、`defaultTools`、raw `continuity` |
| 项目 | `<cwd>/.kiana/settings.json` | 仅项目受信时读取 | 同上，项目值覆盖全局 |
| 项目本地 | `<cwd>/.kiana/settings.local.json` | 仅项目受信；只参与 `permissions`、`hooks` 等分层合并 | 类型化 Settings 键不从该文件读取 |
| 系统/管理员 | `/etc/kiana/settings.json`、`/etc/kiana/managed-settings.json`、`/etc/kiana/enterprise-settings.json` | 严格模式校验；策略键强制 | `continuity`、`cron` 被当作 `FieldSchema::any()` 放行 |

证据：`kiana-config/src/settings/mod.rs:1197-1215`（两个 `settings.json` 路径）、`SettingsScope` 文档；`docs/guide/settings.md` 的“设置文件与优先级”；`strict.rs` 对 `continuity`/`cron` 的放行。

### 现有设置键

| 键 | 形状 | 当前含义 | 证据 |
| --- | --- | --- | --- |
| `sessionShareDestination` | `auto` / `gist` / `radius`，默认 `auto` | `/share` 上传目标；`auto` 优先 Radius，未认证时回退私有 gist | `settings/mod.rs:2143` |
| `defaultProjectTrust` | `Ask` / `Always trust` / `Never trust` | 项目信任默认策略，影响项目设置、`.kiana/agents` 与 `/share` 的读取 | `settings/mod.rs:1363,2546` |
| `externalEditor` | string | `Ctrl+G` 调用的编辑器命令，与 IDE 集成无关 | `settings/schema.rs SettingsInput` |
| `terminal` | object | 终端显示与图片能力，不是 IDE 传输配置 | `settings/schema.rs SettingsInput` |
| `defaultTools` | string[] | 默认工具集；把 `task` 加进来才会暴露子代理委派 | `settings/schema.rs SettingsInput`；`docs/guide/subagents.md` |
| `permissions` | object | 权限模式、命令/路径规则、额外可写根；raw JSON 读取 | `docs/guide/settings.md` 的 `permissions` 对象 |
| `hooks` | `{ EventName: [{ matcher, hooks }] }` | 工具/会话事件钩子；raw JSON 读取 | `docs/guide/settings.md` 的 `schema` 之外键 |
| `continuity` | bool 或 `{enabled, dir, execution, checkpoints, background, work, acceptance}` | Work、后台任务、审批、checkpoint、验收的总开关；默认关闭；raw JSON，无类型化校验 | `kiana-session/src/continuity.rs:109-240`；`settings/strict.rs:292,892` |
| `cron` | bool 或 `{enabled, dir, intervalSecs}` | 定时任务；raw JSON | `settings/strict.rs:292` |

当前**不存在** `ide`、`review`、`git`、`integrations`、`attribution`、`diffTool` 等设置键；也没有把 `/share`、`/bug`、`--serve` 统一到一个配置命名空间。

### 环境变量

| 变量 | 作用 | 现状与坑 |
| --- | --- | --- |
| `KIANA_IDE` | IDE 集成总开关；`0`/`false`/`no`/`off` 关闭，默认启用 | 只由 `app.rs:2825 ide_startup_enabled` 读取；**不在 `kiana --help` 的 Environment Variables 段** |
| `KIANA_IDE_DIR` | lockfile 目录覆盖；默认 `~/.kiana/ide` | `ide/startup.rs:76 agent_ide_dir`；按原样使用，**不做 `~` 展开**；空串视为未设置 |
| `KIANA_CONTINUITY` | continuity 总开关（`1`/`true`/`yes`/`on`） | `continuity.rs:109-138`；settings 显式 `false` 时环境变量不能重新打开 |
| `KIANA_CONTINUITY_DIR` | continuity 状态目录；默认 `<agentDir>/continuity` | `continuity.rs:110-114` |
| `KIANA_CONTINUITY_EXECUTION` | 单独关闭/开启 execution 子功能 | `continuity.rs:127-133`；另有 `CHECKPOINTS`、`BACKGROUND`、`WORK`、`ACCEPTANCE` |
| `KIANA_OFFLINE` | 关闭启动网络操作；IDE 连接也会跳过 | `app.rs:246`；与 `--offline` 等价 |
| `KIANA_CODING_AGENT_DIR` | 覆盖 agent 目录（`~/.kiana/agent`） | `kiana-core/src/config.rs get_agent_dir` |
| `KIANA_API_BASE_URL` | Kiana 托管服务基址；`/share` 查看器与安装/更新接口使用 | `args.rs` Environment Variables 段 |
| `KIANA_SHARE_VIEWER_URL` | `/share` 查看器链接基址 | `session_share.rs`；未设置时只显示 gist 链接并提示 |
| `KIANA_PACKAGE_DIR` | HTML 导出/主题等资源目录覆盖 | `kiana-export/src/lib.rs`；未设置时用编译进二进制的模板 |

### CLI 参数

| 参数 | 作用 | 证据 |
| --- | --- | --- |
| `--offline` | 关闭启动网络操作（等价 `KIANA_OFFLINE=1`） | `args.rs:669`；`app.rs:246` 通过原始 argv 扫描，`Args.offline` 字段本身是死字段 |
| `--serve` / `--serve-addr` / `--serve-token` | 启动事件 daemon；`GET /events`（SSE/WebSocket）、`GET /events/latest?limit=N`、`GET /healthz`（唯一免鉴权） | `args.rs:795-801`；`app.rs:2749-2811` |
| `--export <file> [output]` | 把会话导出为单文件 HTML 后退出 | `args.rs:795` |
| `--tools` / `-t`、`--exclude-tools` / `-xt`、`--no-tools` / `-nt`、`--no-builtin-tools` / `-nbt` | 工具 allowlist 与增删；`--tools +task` 才能让模型使用子代理委派 | `args.rs:411-431`；`docs/guide/tools.md:29` |
| `--agents <json>` | **不存在**：核心 CLI 不解析；只有 `AgentDefinitionLoader::add_flag_json` 库入口 | `agent_definition/mod.rs:498`；`docs/guide/subagents.md:91,370-371` 已注明 |
| `--worktree` / `-w` | **不存在** | `args.rs` 无该参数；主会话隔离未实现 |

### 交互命令

| 命令 | 当前行为 | 证据 |
| --- | --- | --- |
| `/diff [path]` | 展示自会话 baseline 以来的工作区改动；只接受路径过滤 | `slash_commands.rs` diff；`commands/mod.rs:1006-1022`；`commands/diff.rs` |
| `/restore [confirm]` | 不带参数预览最新 checkpoint；`confirm` 才写工作区；continuity 关闭时报 “Checkpoints are not enabled” | `panel_commands.rs:81,527`；`panels.rs:16-19` |
| `/work …` | Work 账本、run、verify/accept、审批；依赖 continuity | `panel_commands.rs:81`；`panels.rs:16-19` |
| `/permissions` / `/tasks` | 权限规则与后台任务面板 | `panel_commands.rs:81` |
| `/share` / `/bug` / `/export` / `/trust` / `/login radius` | 分享、缺陷上报、HTML 导出、保存项目信任、Radius 登录 | `slash_commands.rs:114`；`session_share.rs`；`bug_report.rs`；`commands/mod.rs:928-970` |
| `/ide`、`/review`、`/code-review`、`/commit`、`/pr`、`/worktree`、`/terminal-setup` | **不存在** | 全仓命令分派中无这些字符串 |

### 子代理与评审相关配置

- 定义目录：`<agent-dir>/agents`（用户级，`agent_definition/mod.rs:474`）、`<cwd>/.kiana/agents`（项目级，`:478`）、`/etc/kiana/agents`（策略级，`:483`），以及插件目录；项目级定义**不受项目信任检查影响**（`docs/guide/subagents.md:98`）。
- 定义格式：Markdown + YAML frontmatter；可设 `tools`、`permissionMode`、`model`、`isolation: shared|worktree|cow-clone`、`stages` 等（`docs/guide/subagents.md:147,156`）。
- 内置定义：`general-purpose`、`explore`、`plan`、`reviewer`；`reviewer` 只给 read/ls/grep/find、`PermissionMode::ReadOnly`、`omit_claude_md: true`（`agent_definition/mod.rs:1272-1399`）。
- 启用委派：`task` 工具默认不激活；需要 `--tools +task` 或 `defaultTools` 加 `task`（`agent_session/builtin_tools.rs:145-173`；`subagent/task_tool.rs:40,156`）。
- Work 评审门禁：stage 声明产出 `review_findings` 后，结果写入 `<cwd>/.kiana/reviews/<session-key>/<workId>/<run-key>/<stage>/review.json`；error 级 finding 会把 Completed 改 Failed（`subagent/stages.rs:281,327`；`work_stages.rs:274,500-530`）。

### 外部依赖

- IDE：仓库不含插件；需要外部插件写 `~/.kiana/ide/<port>.lock` 并在 `127.0.0.1:<port>/mcp` 提供 MCP Streamable HTTP（`docs/guide/ide.md`）。
- Git：worktree 隔离需要外部 `git`；checkpoint 使用状态目录下的私有 bare 仓库并隔离全局/系统 git 配置（`checkpoint/mod.rs`）。
- GitHub：`/share` 的 gist 分支需要 `gh` 已安装并 `gh auth login`（`session_share.rs:542-599`）；没有 GitHub App/PR 客户端。
- Radius：`/share` 的 Radius 分支需要 `/login radius` 或 `RADIUS_API_KEY`；`auto` 在未认证时回退 gist。
- 文件系统：`cow-clone` 依赖 btrfs/XFS reflink 或 overlayfs（需要 root/CAP_SYS_ADMIN），不可用时显式 `Unsupported`。

### 现有配置的问题

1. **入口碎片化**：IDE 只有环境变量；continuity 是 raw settings + 环境变量；`/share` 是 settings；`--serve`/`--export` 是 CLI；评审只有 agent 文件和 Work stage；没有 `ide`/`git`/`review`/`integrations` 命名空间。
2. **命名不一致**：环境变量用 `KIANA_IDE`、`KIANA_CONTINUITY_*`，settings 用 camelCase（`sessionShareDestination`），命令用 `/share`、`/restore`；同一个概念在不同层有不同名字。
3. **缺少校验**：`continuity` 与 `cron` 在 strict schema 中是 `FieldSchema::any()`（`strict.rs:292,892`），写错字段不会在加载阶段报错；未知键被保留，拼错也不会生效或纠正（`docs/guide/settings.md` 的“未知键保留”）。
4. **帮助缺失**：`KIANA_IDE`、`KIANA_IDE_DIR` 不在 `kiana --help` 的 Environment Variables 段（`args.rs:879-930`；`docs/guide/ide.md:45`），用户只能从文档或源码发现。
5. **文档与代码漂移**：`docs/guide/ide.md:92-100,179` 说启动清理会删除“进程活着但 workspace 不匹配”的 lockfile，甚至提示会误删其它项目的 live lockfile；实际 `ide/lockfile.rs:232 cleanup_stale_locks(base_dir, _workspace)` 完全忽略 workspace，只删除无法解析或 pid 已死的锁，对无 pid 的锁也保留。代码行为更安全，但文档会误导排障与多项目部署。
6. **`--agents` 只是库入口**：`AgentDefinitionLoader::add_flag_json` 与 `parse_json_definition` 存在，但 CLI 不解析 `--agents`，`parse_json_definition` 没有调用方；settings 的 `agents` 对象也没有读取路径。文档已注明，但 loader 注释仍写“命令行 `--agents <json>`”，容易误读。
7. **评审门禁不可直接调用**：`reviewer` 与 `review.json` 门禁只服务 Work stage 或宿主 `spawn_named_subagent`；普通会话没有 `/review`，而 `task` 默认不激活，用户很难用上。
8. **`/diff` 的 baseline 能力被藏住**：`collect_session_diff_with_runner(cwd, baseline, path_filter, run)` 支持 baseline，但 `commands/mod.rs:1006-1022` 只传路径；用户无法指定对比基线。
9. **continuity 默认关闭导致入口“消失”**：`/restore` 和 `/work` 在关闭时只回报禁用文案；checkpoint、评审门禁、后台任务都没有首次启用提示。
10. **IDE 产品能力未闭环**：没有插件、没有持续上下文、没有诊断、`openDiff` 无调用点（`docs/guide/ide.md:168-183`），当前 IDE 集成的实际用户价值只有“启动时握手 + 一次 trust 通知”。
11. **外部服务依赖没有统一凭据策略**：`gh` 登录、Radius 登录、`KIANA_API_BASE_URL` 各自为政；没有 GitHub token 的凭据存储设计，也没有脱敏选项（`/share` 明确提示未脱敏）。
12. **配置生效时机不一致**：`permissions`、`hooks`、`settings.local.json` 只在会话创建时装配，`/reload` 不重建（`docs/guide/settings.md`）；IDE 只在启动连接一次，配置变更必须重启。

## 建议的配置形态

### 原则

- **沿用现有 `settings.json` 体系**：三个作用域、camelCase 键、嵌套对象递归合并、普通数组替换、`kiana-json` 字节稳定写入；不引入新的配置文件格式。
- **新增命名空间而不是散落键**：`ide`、`git`、`review`、`integrations` 四个顶层对象；`continuity` 从 raw JSON 升级为类型化对象，保留 bool 与旧对象形状的兼容读取。
- **环境变量降级为部署覆盖**：`KIANA_IDE*`、`KIANA_CONTINUITY*` 仍可用，但优先级低于显式 settings；settings 显式 `false` 不能被环境变量重新打开（保持现有安全语义）。
- **凭据不进 settings**：GitHub/GitLab/Slack token 只从环境变量或系统凭据存储读取；settings 只存开关与非敏感参数。
- **校验失败 fail-closed**：枚举值、范围、路径在加载时校验并产生诊断；未知键继续保留，但对已知命名空间内的拼写错误给出 warning。

### 目标 `settings.json` 示例

```json
{
  "ide": {
    "autoConnect": true,
    "autoInstallExtension": true,
    "contextSharing": "perTurn",
    "diagnostics": true,
    "diffTool": "ide",
    "initializeTimeoutMs": 10000
  },
  "git": {
    "statusContext": {
      "enabled": true,
      "recentCommits": 5,
      "maxDirtyFiles": 50
    },
    "attribution": {
      "commit": true,
      "trailer": "Co-Authored-By: Kiana <noreply@kiana.dev>"
    },
    "worktree": {
      "enabled": true,
      "root": ".kiana/worktrees"
    }
  },
  "review": {
    "defaultEffort": "medium",
    "defaultScope": "uncommitted",
    "gate": {
      "blockOnError": true,
      "confirmOnWarning": true
    },
    "fix": {
      "enabled": true
    }
  },
  "integrations": {
    "github": {
      "enabled": true,
      "prComments": false,
      "auth": "gh"
    },
    "gitlab": {
      "enabled": false
    },
    "slack": {
      "enabled": false
    }
  },
  "continuity": {
    "enabled": true,
    "dir": "/home/me/.kiana/continuity",
    "execution": true,
    "checkpoints": true,
    "background": true,
    "work": true,
    "acceptance": true
  }
}
```

说明：

- `ide.lockfileDir` 未写时默认 `~/.kiana/ide`；如果允许自定义，必须统一做 `~` 展开（当前 `KIANA_IDE_DIR` 与 `continuity.dir` 都不展开，这是现有坑）。
- `git.attribution.trailer` 中的邮箱是占位符，落地时应由产品定义；默认可以关闭，由用户显式开启。
- `review.defaultScope` 与 `review.defaultEffort` 直接映射到 `/review` 的默认参数；`review.gate` 复用现有 `ReviewGateSummary` 的 error/warning 语义。
- `integrations.github.auth: "gh"` 表示复用系统 `gh` 登录；后续可增加 `"tokenEnv": "KIANA_GITHUB_TOKEN"`，但不要把 token 写进 settings。
- `continuity.checkpoints` 建议默认开启（Claude Code 的 rewind 是默认可用的），`work`/`acceptance`/`background` 仍默认关闭，避免改变 Work 的安全边界。

### 建议新增的命令与工具入口

| 入口 | 作用 | 复用点 |
| --- | --- | --- |
| `/ide status\|connect\|disconnect\|reconnect` | 查看 lockfile、workspace、协议版本、最后上下文时间；手动重连 | `ide/startup.rs` 的 `connect_for_workspace`/`install_connection`，补 disconnect 清理 |
| `/review [--effort low\|medium\|high\|xhigh\|max] [--scope uncommitted\|base:<ref>\|commit:<sha>\|path:<glob>] [--fix] [--comment]` | 启动只读评审，输出 severity + file:line + summary；`--fix` 把 findings 交给主代理修复 | 内置 `reviewer` 定义、`review_findings` schema、`ReviewGateSummary`、`collect_session_diff_with_runner` |
| `/commit [--message …] [--trailer …]` | 汇总暂存改动、生成提交信息、按 `git.attribution` 追加 trailer | bash 工具 + `git` 命令权限规则；不新增默认写权限 |
| `/pr [--draft] [--base …]` | 推送分支并创建 PR；先只支持 `gh`，再加 GitHub App | `gh` 检测/登录复用 `session_share.rs` 的检测逻辑 |
| `/worktree [create\|list\|remove]` | 主会话级 worktree 隔离 | `subagent/isolation.rs` 的 `create_workspace`、ownership/sweep |
| `/terminal-setup` | 写 shell 集成（Shift+Enter、OSC 标题） | 新增；默认只打印建议，不自动修改用户配置 |
| `ide_diagnostics` 工具 | 按 path/range/severity 取 IDE 诊断 | 新增 MCP/IDE 方法；失败时返回可读错误，不阻塞回合 |
| `git_status` / `git_diff` 工具 | 结构化 git 状态与 diff，供模型与 `/review` 共用 | 复用 `footer_data_provider` 的 `find_git_paths`/branch 解析与 `/diff` 的 git 调用封装 |

### 迁移与落地阶段

1. **配置层（S）**：把 `continuity` 从 raw 读取迁到类型化结构，保留 bool 与旧对象形状；新增 `ide`/`git`/`review`/`integrations` 的 schema、默认值与 strict 白名单；把 `KIANA_IDE`/`KIANA_IDE_DIR` 写进 `--help`。
2. **入口层（S/M）**：`/ide status`、`/review`（复用 reviewer + findings schema）、git 状态注入到 system prompt、`openDiff` 接到 `edit`/`write`/`apply_patch`。
3. **工作流层（M）**：`/commit`、`/pr`、review scope/fix、IDE 诊断、持续 contextUpdate、主会话 worktree。
4. **平台层（L）**：VS Code 插件、GitHub App/Actions、GitLab/Slack/云任务；桌面端不做原生，优先 `--serve` + Web。

### 校验与文档

- 新键全部走 `settings_object!` 与 `kiana-json`；写入仍遵守“只覆盖本会话修改字段”，未知键保留。
- 枚举/范围校验失败时拒绝该键并给出带文件、键路径的诊断；`continuity` 旧形状不报错，按现有语义解释。
- 修正 `docs/guide/ide.md` 的 lockfile 清理描述，使其与 `cleanup_stale_locks` 一致；补充 `--agents` 未实现、`openDiff` 无生产调用点、`/diff` baseline 未暴露的说明。
- `/review` 的 `review.json` 版本、路径与门禁语义写进 `docs/guide/subagents.md` 或新页；`review.json` 继续走严格写读回验。

## Kiana 独有能力

- **CoW clone 子代理隔离**：`IsolationMode::CowClone` 先尝试 btrfs/XFS reflink，失败再尝试 overlayfs；不可用时显式 `Unsupported`，不会静默退化为 `shared`。配套 baseline/delta 用临时 index 重建基线并生成 `git apply --binary` 可重放补丁，ownership 记录支持崩溃回收（`subagent/isolation.rs:118,365`；`docs/guide/subagents.md:300-302`）。Claude Code / Codex 没有公开等价的 CoW 隔离。
- **可审计的评审门禁**：评审结果不是一次性文本，而是带版本的 `review.json`，按会话/work/run/stage 命名空间隔离；error 级 finding 会把 Work 的 Completed 终态改写为 Failed，形成“评审阻断交付”的硬门禁（`subagent/stages.rs:37,281,327`；`work_stages.rs:274,500-530`）。这比 Claude Code / Codex 的会话内 review 报告更适合作为 Work 流水线的审计产物。
- **私有 checkpoint 存储**：checkpoint 不是用户仓库里的 commit，而是状态目录下的私有 bare 仓库，隔离 `GIT_CONFIG_GLOBAL/SYSTEM`、固定 author、禁用 hooks/gpg/gc/fsmonitor；restore 先做 restore-transaction 快照，跳过用户编辑的文件（`checkpoint/mod.rs`）。这使 `/restore` 不会污染用户历史。
- **双目的地 `/share`**：同一命令支持 Radius artifact（组织内可见）与私有 GitHub gist，`auto` 在 Radius 未认证时回退 gist；查看器链接由 `KIANA_API_BASE_URL`/`KIANA_SHARE_VIEWER_URL` 控制（`session_share.rs`）。Claude Code / Codex 没有等价的“组织 artifact + gist 回退”语义。
- **单文件自包含 HTML 导出**：模板、CSS、viewer JS、会话数据与 base64 全部嵌入一个 HTML，可离线打开；`KIANA_PACKAGE_DIR` 未设置时使用编译进二进制的资产（`kiana-export/src/lib.rs`）。
- **本地事件 daemon**：`--serve` 暴露 `/events`（SSE/WebSocket）、`/events/latest?limit=N` 与免鉴权 `/healthz`，其余端点要求 bearer token（`app.rs:2749-2811`；`docs/guide/daemon.md`）。它比 Claude Code 的本地 CLI 更适合被外部 UI/自动化嵌入，也比 Codex app-server 的协议面更简单。
