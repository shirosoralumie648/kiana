# 沙箱与网络控制

## 现状

Kiana 的沙箱已经是一套可用的 Linux 实现，而不是只有类型定义：`kiana-sandbox` 提供三档策略（`read-only` / `workspace-write` / `danger-full-access`）、bubblewrap 主后端、Landlock 回退、relay 监督进程、以及被 shell / MCP stdio / 文件写入共用的 `ExecutionPolicy`。会话默认路径已经接上：没有任何权限配置时 `Core::new` 安装 `PermissionMode::Workspace`（`crates/kiana-session/src/agent_session/core_init.rs:195-215`），`execution_context_for` 据此构造 `workspace-write` 沙箱（`crates/kiana-session/src/agent_session/setup.rs:147-204`），bash / powershell / `execute_bash` / `write` / `edit` / `apply_patch` / MCP stdio 都已接入（`crates/kiana-tools/src/bash.rs:313`、`crates/kiana-tools/src/powershell.rs:107`、`crates/kiana-session/src/agent_session/mod.rs:4229`、`crates/kiana-sandbox/src/execution_policy.rs:340`、`crates/kiana-mcp/src/transports/stdio.rs:634`）；另有 `kiana doctor` 自检（`crates/kiana-coding-agent/src/doctor.rs:946`）。成熟度判断：Linux x86_64 上「文件写 + 网络总开关」这条主线完整且比 Claude Code 默认更严格，但平台面缺 macOS Seatbelt 与 Windows 后端（在现代 Mac / 原生 Windows 上默认 Workspace 模式会 fail-closed，等于没有可用的 shell），能力面缺 seccomp、域名级网络控制、Unix socket 隔离、读限制与凭据掩码，配置面则只有环境变量和权限模式，没有 `sandbox` 设置命名空间、`--sandbox` 或 `/sandbox`，且 shell 与 MCP 的优先级规则相反。文档对现状的描述已落后于代码（`docs/guide/sandbox.md` 的权限模式表漏了 `workspace`，限制段仍称「default/accept-edits 未设置策略时直接在宿主机运行」）。

## 功能清单

> 参照来源：Claude Code 官方 Sandboxing 文档（https://code.claude.com/docs/en/sandboxing）与 Codex 官方 Agent approvals and security 文档（https://learn.chatgpt.com/codex/agent-approvals-security），2026-11-25 读取。表中标「参照细节待确认」的条目，官方页面未给出明确说明。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| Linux bubblewrap 后端 | 完整：bubblewrap，WSL2 同 Linux，另用 socat 做代理转发 | 完整：bwrap + seccomp | ✅完整 | `crates/kiana-sandbox/src/bwrap.rs:23` `working_bwrap`（`KIANA_BWRAP`/PATH + 500ms 探针 + 成功永久缓存）；`bwrap.rs:62` `build_args`（`--ro-bind / /`、私有 `/tmp`、`--bind` 可写根、受保护子路径、`--unshare-*`、`--cap-drop ALL`）；`lib.rs:236` `SandboxManager::new` | P0 | S | 保持；补 seccomp 与启动探针预热 |
| Linux Landlock 回退 | ❌缺失（bwrap 不可用时不隔离） | ❌缺失（Linux 只有 bwrap+seccomp） | ✅完整 | `landlock.rs:102` `new_with_extra_writable_roots`；`:249` `abi_can_enforce`（ABI<3，或禁网策略下 ABI<4 均拒绝）；`:263` `write_access_mask`；`:290` `writable_root_access` 排除 `MAKE_CHAR/MAKE_BLOCK/IOCTL_DEV`；`lib.rs:899` `probe_backends` | P2 | M | 保留为 Linux 回退；把「丢失 `.git`/`.kiana` 保护」升级为事件而不只是 stderr |
| macOS Seatbelt 后端 | 完整：Seatbelt | 完整：`sandbox-exec -p` | ⚪stub | `lib.rs:77-95` `SandboxType::MacosSeatbelt`；`lib.rs:405` `with_type` 返回 `Err(SandboxError::Unsupported("macos-seatbelt"))` | P0 | L | 实现 `(version 1)` profile：`(allow default)` + `(deny file-write* (subpath ...))` + 按策略 deny 网络 |
| Windows 沙箱后端 | ❌缺失：原生 Windows 不沙箱，需 WSL2 | 完整：MXC（`elevated`/`unelevated` 为旧回退） | ❌缺失 | `spawn.rs:71-76`、`:146-153` 只有 `CREATE_NO_WINDOW` / `DETACHED_PROCESS + CREATE_NEW_PROCESS_GROUP`，是窗口/进程组控制而非隔离；`lib.rs:360` `with_type` 对非 Linux 的 bwrap/Landlock 返回 `Unsupported` | P0 | L | 先让 Workspace 模式在 Windows 明示不可用（doctor FAIL + 启动错误码），再评估 AppContainer/受限令牌；不要把进程组当沙箱 |
| seccomp 过滤 | 部分：可选 seccomp，用于阻断 Unix socket | 完整：bwrap + seccomp 默认启用 | ❌缺失 | `crates/kiana-sandbox/Cargo.toml` 依赖只有 `thiserror`/`tokio`/`libc`，无 seccomp crate；`bwrap.rs:62` 参数无 `--seccomp` | P1 | M | 用 seccompiler 生成 BPF（禁 `AF_UNIX`、`io_uring` 等，可配置），bwrap 以 `--seccomp <fd>` 加载 |
| 三档策略模型 | 部分：`sandbox.enabled` 单开关 + 权限模式，不是文件系统三档 | 完整：`read-only`/`workspace-write`/`danger-full-access` | ✅完整 | `policy.rs:14` `SandboxPolicy`；`:40` `DEFAULT_PROTECTED_SUBDIR_NAMES`；`:87` `requires_sandbox`；`lib.rs:814` `BackendPreference` | P0 | S | 保持；在 settings 中用同名三值暴露 |
| 可写根（cwd + addDirs） | 完整：`--add-dir` / `permissions.additionalDirectories` | 完整：`writable_roots`（该页未列，参照细节待确认） | ✅完整 | `setup.rs:97` `WORKSPACE_DIRECTORY_KEYS`；`setup.rs:165-181` Workspace 分支合并 `workspace_roots` 与 additional；`policy.rs:69` `workspace_write_with_roots` | P0 | S | 保持；让 MCP 与 shell 共用同一份 roots |
| 临时目录策略 | 完整：每用户 temp 可写 | 完整：`/tmp` 属于工作区 | ✅完整（仅 bwrap） | `bwrap.rs:86-104` `--tmpfs /tmp`，cwd 位于 `/tmp` 时回挂；Landlock `read-only` 下 `/tmp` 也只读（`docs/guide/sandbox.md` Landlock 段） | P2 | S | 增加 `filesystem.tmp`（private / host / off），Landlock 下明确降级 |
| 受保护只读子路径 | 完整：`.claude*`、`.mcp.json`、shell rc、`.git/hooks` 等大清单 | 完整：`.git`/`.agents`/`.codex`/`.aws` 递归 | 🟡部分 | `policy.rs:40` 固定 `[".git",".kiana"]`；`bwrap.rs:131-146` 仅 bwrap 生效；`lib.rs:520` `enforces_read_only_subpaths` 只对 Bubblewrap 返回 true；Landlock 无减法规则（`policy.rs:24-27` 注释） | P1 | M | 扩充默认清单对齐 Codex；Landlock 下显式产生 degraded 事件；允许用户增删 |
| 用户自定义只读子路径 | 完整：`sandbox.filesystem.denyWrite` | 完整：`filesystem.deny`（键名待确认） | 🟡部分（仅 API） | `policy.rs:131` `with_read_only_subpaths` 的唯一调用点是 `lib.rs:975` 的测试 | P2 | S | 接入 `sandbox.filesystem.readOnlySubpaths`，与默认清单合并 |
| 读取限制（denyRead/allowRead） | 完整：`filesystem.denyRead`/`allowRead`，窄路径优先 | 完整：`filesystem.read`/`deny`（键名待确认） | ❌缺失 | `bwrap.rs:76` `--ro-bind / /` 全盘可读；`landlock.rs:8-9` 只覆盖写类文件系统与 TCP；`execution_policy.rs:376-378` `ToolInput::FileRead` 直接 Allow | P1 | L | bwrap 用 tmpfs/空目录 mask `denyRead`；Landlock 无法减读，只能 bwrap，缺失时发降级事件；先把 `sensitive.rs` 清单映射进来 |
| 凭据文件保护（沙箱层） | 完整：`sandbox.credentials.files` 支持 `deny`/`mask` | 部分：受保护路径含 `.aws`（页面） | 🟡部分 | `crates/kiana-permissions/src/sensitive.rs:29-51` `HOME_DENY_PREFIXES`、`:74` `sensitive_path_reason`；只作用于工具参数检查，shell 内 `cat ~/.ssh/id_rsa` 不受限 | P1 | M | 把同一清单灌入沙箱 `denyRead`（bwrap 可立即做），再扩展 `mask` |
| 执行环境变量剥离 | 完整：`credentials.envVars` deny/mask + `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` | 参照细节待确认 | 🟡部分 | `crates/kiana-mcp/src/transports/stdio.rs:197-204` `is_sensitive_env_name`（`*_KEY`/`*_TOKEN`/`*_SECRET`/`*_PASSWORD`/`*_CREDENTIAL`）、`:226`/`:247` 白名单、`:565` `env_clear`；`crates/kiana-tools/src/bash_executor.rs:330` shell 使用 `scrubbed_shell_env` | P2 | S | 把名单提到 settings，支持 `deny`/`mask` 两态并提供按 server/命令覆盖 |
| 网络总开关 | 完整：默认无直连，经代理出网 | 完整：`network_access` / `[permissions.x.network] enabled` | 🟡部分 | `policy.rs:17`/`:51`/`:120` `network_access`；`bwrap.rs:169` 条件 `--unshare-net`；`landlock.rs:48-49` TCP bind/connect；`setup.rs:177-178` Workspace 固定 `workspace_write_with_roots`（无网），用户无入口开网 | P1 | S | 增加 `sandbox.network.enabled`；默认 false，workspace 打开须显式 |
| 域名白/黑名单 | 完整：`allowedDomains`/`deniedDomains`/`strictAllowlist` | 完整：`domains` 的 allow/deny，deny 优先 | ❌缺失 | 无相关符号；`lib.rs:869` `select_backend` 只做整命名空间开关 | P1 | L | netns 内起本地 HTTP/SOCKS 代理做域名过滤，bwrap 注入代理环境变量 |
| 出网代理（HTTP/SOCKS）与 TLS 终止 | 完整：`httpProxyPort`/`socksProxyPort`，TLS terminate 支撑 mask | 完整：`enable_socks5`/`enable_socks5_udp`/`allow_upstream_proxy` | ❌缺失 | 同上一行；无代理配置、无环境变量注入 | P2 | L | 与域名策略一起实现；允许用户自带本地代理 |
| Unix socket 隔离 | 完整：`allowUnixSockets`/`allowAllUnixSockets`（配合 seccomp） | 完整：`unix_sockets`/`dangerously_allow_all_unix_sockets` | ❌缺失 | `landlock.rs:8-9` 明确不覆盖 Unix socket；`docs/guide/sandbox.md` 限制段：bwrap 不隐藏 `/var/run/docker.sock` | P1 | M | bwrap 用 tmpfs 或只读空目录遮住 `/var/run` 等路径；seccomp 兜底 |
| 本地回环绑定控制 | 完整：`allowLocalBinding`（macOS） | 完整：`allow_local_binding`，默认 false | ⚪stub | 无配置项；Linux netns 下 localhost 天然私有（`bwrap.rs:169`），macOS 尚无后端 | P2 | S | 随 Seatbelt 一并实现，默认拒绝 |
| 凭据遮蔽 mask / 代理注入 | 完整：`mask` + `injectHosts` + `tlsTerminate` | 部分：有代理，mask 参照细节待确认 | ❌缺失 | 无相关符号 | P2 | L | 依赖代理层；先做 deny，mask 后置 |
| 后端不可用 fail-closed | 部分：默认无沙箱运行，只有 `failIfUnavailable=true` 才退出 | 参照细节待确认（页面未声明通用初始化 fail-closed） | ✅完整 | `lib.rs:422` `fail_closed`；`execution_policy.rs:124` `ExecutionStatus`；`bash.rs:526` "refusing to run unsandboxed" | P0 | S | 保持；把该语义写进配置文档与 doctor 输出 |
| 启动期失败/告警 | 完整：`sandbox.failIfUnavailable` 启动即退出 | 参照细节待确认 | 🟡部分 | 后端缺失只在第一条命令暴露；`lib.rs:805` `warn_degradation_once` 仅在降级时 eprintln；`doctor.rs:946` 只在手动执行时检查 | P1 | S | 增加 `sandbox.failIfUnavailable`；启动诊断输出 WARN/FAIL，不静默 |
| 降级事件 `sandbox.degraded` | 参照细节待确认 | 参照细节待确认 | 🟡部分 | `lib.rs:114-136` `SandboxDegradation`、`:129` `EVENT_NAME="sandbox.degraded"`、`:498` `degradation()`；全仓无发射点、无消费者 | P1 | S | 在会话启动与 spawn 决策处发到事件总线/遥测，UI 显示「已降级」 |
| 失败后升级审批 / 非沙箱重试 | 完整：`dangerouslyDisableSandbox` + `allowUnsandboxedCommands`（strict 模式可禁用） | 完整：approval 模式可升级 | ❌缺失 | `execution_policy.rs:124` `allows_automatic_retry` 只有 `BackendUnavailable`；无 ask/retry 路径 | P1 | M | 增加 `SandboxDenied` 状态与单次用户确认；默认拒绝并写审计 |
| `excludedCommands` | 完整：`sandbox.excludedCommands`，`Bash(...)` 语法 | 参照细节待确认 | ❌缺失 | 无命令匹配器；`ExecutionPolicy` 只按工具与路径判断 | P2 | S | 复用权限规则的 `Bash(...)` 语法，默认拒绝宽模式 |
| `autoAllowBashIfSandboxed` | 完整 | 参照细节待确认 | ❌缺失（沙箱内命令仍逐条走 Ask） | `crates/kiana-session/src/agent_session/tool_policy.rs:437` `bash_refusal` 对每条命令走权限引擎 | P2 | S | 与权限引擎联动：策略为 workspace-write 且路径检查通过时自动放行 |
| 执行状态与 relay | 参照细节待确认 | 参照细节待确认 | ✅完整 | `relay.rs:1-40` 设计说明、`:148` `parse_status`；`execution_policy.rs:124` `ConfirmedExit`/`Unconfirmed`/`BackendUnavailable`/`Interrupted` | P1 | S | 保持；把 `Unconfirmed` 显示到 UI 并禁止自动重试 |
| Bash / PowerShell / `!` 命令接入 | 完整：Bash/PowerShell/Monitor；`!` 多数会话不沙箱 | 完整 | ✅完整 | `crates/kiana-tools/src/bash.rs:313`/`:489`/`:513`；`powershell.rs:107`/`:230`；`mod.rs:4229` `execute_bash` | P0 | S | 保持 |
| 文件写入统一门禁 | 部分：内置文件工具在沙箱外，只受权限规则 | 参照细节待确认 | ✅完整 | `execution_policy.rs:340` `resolve`、`:401` `resolve_write_target`、`:418` `check_write_path`（READ_ONLY/OUTSIDE_WORKSPACE/PROTECTED_PATH）；write/edit/apply_patch 共用 | P0 | S | 保持；用 `openat2(RESOLVE_BENEATH)` 收敛 TOCTOU |
| MCP stdio 子进程沙箱 | 缺失：MCP 服务器在沙箱外全权运行 | 部分：代理不覆盖 MCP | 🟡部分 | `crates/kiana-mcp/src/transports/stdio.rs:459`/`:604`/`:634`；`crates/kiana-builtin-extensions/src/mcp/runtime.rs:681-704`；`crates/kiana-coding-agent/src/app.rs:2440-2506`；settings `addDirs` 不参与、`OnceLock` 只安装一次、env 策略反向优先 | P1 | M | 每会话构造并注入 manager；统一 roots、优先级与热更新 |
| MCP HTTP/SSE 出网策略 | 缺失：MCP 不在沙箱内 | 部分：代理不覆盖 MCP | ❌缺失 | `runtime.rs:739-746` `config_has_url` 早返回 HTTP transport，完全绕过沙箱与策略 | P1 | M | HTTP 传输接入域名策略/代理；至少拒绝未允许域并给诊断 |
| Hooks 命令沙箱 | 缺失：hooks 在沙箱外全权运行（文档明示） | 参照细节待确认 | ❌缺失 | `crates/kiana-hooks/src/command.rs:141` `run_command`、`:186` `spawn`、`:269` `/bin/sh -c`，无 `SandboxManager` | P2 | M | hook 默认继承会话执行策略；可配置按 hook 豁免 |
| Cron 脚本沙箱 | 无对应能力 | 无对应能力 | 🟡部分 | `crates/kiana-coding-agent/src/cron/runner.rs:492`、`:556` 只用 `SandboxManager::from_env`，不读权限模式；未设置策略则宿主运行 | P2 | S | 默认继承会话策略或 `workspace-write`，保留环境变量覆盖作为逃生舱 |
| 扩展 `user_bash` 执行环境 | 参照细节待确认 | 参照细节待确认 | 🟡部分 | `mod.rs:4213-4227` 只做权限检查；扩展返回 `Result` 或自带 `operations` 时由扩展自行执行（`docs/guide/sandbox.md`） | P2 | M | 只接受宿主注入的 operations；对扩展自带执行标记 trusted 并要求显式授权 |
| settings `sandbox` 命名空间 | 完整：`sandbox.*` 全量命名空间 | 完整：`[permissions.*]` 配置档案 | ❌缺失 | `crates/kiana-config/src` 全目录无 `sandbox` 符号；`schema.rs:913` 已知键不含；`strict.rs:233` 只校验 `permissions` 对象 | P1 | M | 新增 typed `SandboxSettings`，纳入严格诊断与分层合并 |
| CLI `--sandbox` | 完整：`/sandbox` + settings | 完整：`--sandbox` | ❌缺失 | `crates/kiana-coding-agent/src/cli/args.rs:190` 只有 `permission_mode`；无 `--sandbox`（`docs/guide/sandbox.md` 明示） | P1 | S | `--sandbox <mode>`、`--sandbox-backend <auto / bwrap / landlock / none>` |
| `/sandbox` 面板命令 | 完整 | 参照细节待确认 | ❌缺失 | `crates/kiana-core/src/slash_commands.rs:114` 25 条无沙箱；`crates/kiana-session/src/panel_commands.rs:81` 只有 permissions/tasks/work/restore | P1 | S | 显示后端、策略、降级原因、可写根，允许切换并持久化到 local |
| `kiana doctor` 沙箱自检 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `doctor.rs:908` `SandboxPolicyMode`、`:946` `evaluate_sandbox`（Unset→WARN、Invalid→FAIL、Enabled 无后端→FAIL）、`:1004` `probe_sandbox`（bwrap 路径/版本、Landlock ABI） | P2 | S | 增加网络策略、受保护路径、容器环境信息 |
| 环境变量文档与启动校验 | 不适用（settings 驱动） | 不适用（config.toml 驱动） | 🟡部分 | `args.rs:879` 起的 Environment Variables 段没有 `KIANA_SANDBOX*`；`docs/guide/sandbox.md` 环境变量节自认「未出现在 --help」 | P2 | S | 加入 help；启动时校验非法值并 fail-fast |

## 用户现在怎么配置

现状是「环境变量 + 权限模式 + settings 的 permissions 键」三处拼接，没有独立的沙箱配置面。

### 1. 环境变量（仅沙箱层读取）

| 变量 | 取值 | 作用 | 证据 |
|---|---|---|---|
| `KIANA_SANDBOX_POLICY` | `read-only` / `readonly`、`workspace-write` / `workspace`、`danger-full-access` / `danger` / `none` / `off` / `disabled` | 构造 `SandboxPolicy`；未设置/空串表示不启用；非法值 fail-closed | `crates/kiana-sandbox/src/lib.rs:310` `from_env` |
| `KIANA_SANDBOX` | `auto`、`bwrap` / `bubblewrap`、`landlock`、`none` / `off` / `disabled` / `false` | 选择后端；显式值失败时不切换 | `lib.rs:826` `parse_backend_preference`、`:869` `select_backend` |
| `KIANA_BWRAP` | 可执行文件路径 | 覆盖 PATH 中的 bwrap，仍要过探针 | `bwrap.rs:23` |
| `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE` | `read-only` / `default` / `workspace` / `accept-edits` / `bypass` / `off` | 权限层模式，间接决定执行策略 | `crates/kiana-permissions/src/policy.rs:1044`、`src/lib.rs:74` |

典型组合：

```bash
KIANA_SANDBOX_POLICY=workspace-write \
KIANA_SANDBOX=bwrap \
KIANA_BWRAP=/usr/local/bin/bwrap \
kiana --permission-mode workspace --add-dir /data/shared
```

### 2. 设置文件

三个位置（`docs/guide/getting-started.md:450-455`）：

| 位置 | 作用域 |
|---|---|
| `~/.kiana/agent/settings.json`（可用 `KIANA_CODING_AGENT_DIR` 改 `<agentDir>`） | 全局 |
| `<cwd>/.kiana/settings.json` | 项目，项目受信后加载 |
| `<cwd>/.kiana/settings.local.json` | 项目本地，仅项目受信后加载，参与 `permissions` 等分层合并 |

参与沙箱的字段全部在 `permissions` 下（`crates/kiana-config/src/settings/permissions.rs:162-175` 的 `merge_permission_settings`；`setup.rs:97`）：

```json
{
  "permissions": {
    "mode": "workspace",
    "addDirs": ["/data/shared"],
    "workspaceRoots": ["/data/shared"],
    "additionalDirectories": ["/tmp/build"]
  }
}
```

- `permissions.mode`：`read-only` / `workspace` / `default` / `accept-edits` / `bypass`（`crates/kiana-permissions/src/mode.rs:35-42`）。
- `permissions.addDirs` / `workspaceRoots` / `additionalDirectories`：三者等价，只扩展 `workspace-write` 的可写根；`read-only` 下被忽略。
- 顶层 `sandbox` 键不存在：`crates/kiana-config/src` 全目录没有 `sandbox` 符号，`schema.rs:913` 的已知键不含它，`strict.rs:233` 的严格诊断只覆盖 `permissions` 已知字段；写 `sandbox` 不会生效。

### 3. CLI

| 入口 | 说明 | 证据 |
|---|---|---|
| `--permission-mode <read-only / workspace / default / accept-edits / bypass>` | 覆盖 settings/env 的权限模式；`workspace` 会显式安装 `workspace-write` 沙箱 | `args.rs:190`、`:467`、`:487` |
| `--add-dir <path>` | 追加可写根；只进 shell/文件门禁的 roots | `args.rs:533-545`、`:782` |
| `--allow` / `--deny` | 权限层规则，不是沙箱；`--allow` 不代表 OS 层放行 | `args.rs:192-196` |
| `kiana doctor` | 打印沙箱策略与后端探针结果 | `args.rs:748`、`doctor.rs:946` |

不存在 `--sandbox`、`kiana sandbox` 子命令或 `/sandbox` 斜杠命令（`docs/guide/sandbox.md`「诊断与排查」明确说明；`slash_commands.rs:114`、`panel_commands.rs:81` 均无沙箱项）。

### 4. 当前配置面的问题

1. **入口分散**：三个环境变量、两个 CLI 参数、`permissions` 下四个键、一个 doctor 命令；没有任何地方能一次看到「当前沙箱长什么样」。
2. **命名反直觉**：`KIANA_SANDBOX` 是「后端选择」，`KIANA_SANDBOX_POLICY` 才是「策略」；用户经常把 `KIANA_SANDBOX=read-only` 当成策略设置（实际会被当成未知值，落入自动探测）。
3. **没有 settings 命名空间与 schema 校验**：`sandbox.*` 不被 `kiana-config` 识别，严格诊断不会校验，拼错的键静默无效；策略拼错只能在第一条命令时得到 `BackendUnavailable`/`INVALID_CONFIG`。
4. **shell 与 MCP 优先级相反**：shell 在 `read-only`/`workspace`/`bypass` 分支完全忽略 `KIANA_SANDBOX_POLICY`（`setup.rs:152-181`），MCP 却让非空 `KIANA_SANDBOX_POLICY` 或 `KIANA_SANDBOX=none` 覆盖权限模式（`app.rs:2466` `resolve_mcp_sandbox_policy`）。同一进程里两个子系统的「谁说了算」不一致。
5. **MCP 的可写根与生命周期不同步**：进程级默认只用 `flags.add_dirs`，不看 settings 的 `permissions.addDirs`（`app.rs:2506`）；`OnceLock` 首个会话安装后不再更新，运行期切换权限模式对 MCP 无效（`runtime.rs:681-690`）。
6. **关键项不可配置**：受保护子路径固定 `.git`/`.kiana`；网络只能在策略选择时间接开关；读限制、Unix socket、临时目录、seccomp、凭据掩码全部没有入口。
7. **启动期无校验**：非法 `KIANA_SANDBOX_POLICY` 不会阻止启动，只在第一条 shell 命令或第一次文件写入时报错；两个后端都不可用时启动也不警告，只有 `kiana doctor` 能提前发现。
8. **旁路不一致**：cron 只读环境变量、不读权限模式（`cron/runner.rs:556`）；hooks 完全不经过沙箱（`kiana-hooks/src/command.rs:186`）；扩展 `user_bash` 自带 `operations` 时由扩展负责执行环境（`mod.rs:4213-4227`）。
9. **文档与代码漂移**：`docs/guide/sandbox.md` 的「权限模式与沙箱的映射」表没有 `workspace` 行，限制段仍写「`default` / `accept-edits` 未设置 `KIANA_SANDBOX_POLICY` 时 shell 直接在宿主机运行」；但 CLI 无配置时 `core_init.rs:195-215` 已安装 `Workspace` 模式，默认是有沙箱的。
10. **环境变量不在 `--help`**：`args.rs:879` 起的 Environment Variables 段没有任何 `KIANA_SANDBOX*`，用户只能从 `docs/guide/sandbox.md` 发现。

## 建议的配置形态

沿用现有的 `settings.json` 分层与严格诊断，新增一个与 `permissions` 平行的 `sandbox` 命名空间：`permissions` 继续回答「用户是否允许」，`sandbox` 回答「命令在什么环境里跑」。环境变量保留为兼容别名（读取时打印一次 deprecation 诊断），不新起 TOML/YAML 格式。

```json
{
  "permissions": {
    "mode": "workspace",
    "addDirs": ["/data/shared"]
  },
  "sandbox": {
    "mode": "workspace-write",
    "backend": "auto",
    "bwrapPath": "/usr/bin/bwrap",
    "failIfUnavailable": true,
    "onFailure": "fail",
    "filesystem": {
      "writableRoots": ["/data/shared"],
      "readOnlySubpaths": [".git", ".kiana", "target/release"],
      "denyRead": ["~/.ssh", "~/.aws", "~/.config/gh"],
      "allowRead": ["~/projects"],
      "tmp": "private"
    },
    "credentials": {
      "files": [
        { "path": "~/.ssh", "mode": "deny" },
        { "path": "~/.aws/credentials", "mode": "deny" }
      ],
      "envVars": [
        { "name": "GITHUB_TOKEN", "mode": "deny" },
        { "name": "NPM_TOKEN", "mode": "mask", "injectHosts": ["registry.npmjs.org"] }
      ]
    },
    "network": {
      "enabled": false,
      "allowedDomains": ["crates.io", "*.github.com"],
      "deniedDomains": ["*.internal.example"],
      "httpProxyPort": 0,
      "allowLocalBinding": false
    },
    "excludedCommands": ["docker compose *"],
    "autoAllowBashIfSandboxed": true
  }
}
```

配套约定：

1. **字段语义**：`sandbox.mode` 沿用稳定三值 `read-only` / `workspace-write` / `danger-full-access`；`backend` 沿用 `auto` / `bwrap` / `landlock` / `none`；`writableRoots` 与 `permissions.addDirs` 取并集（保留现有三个别名，新增 `filesystem.writableRoots` 作为统一写法）。`network.enabled` 默认 false，与当前 `workspace-write` 一致；打开需要显式配置，且在项目层需要用户设置或 managed 允许。
2. **优先级**：managed > CLI（`--sandbox` / `--sandbox-backend`）> local > project > user > 兼容环境变量。安全相关键单向收紧：`credentials.*`、`denyRead`、`allowUnsandboxedCommands` 的项目/local 条目只能增加限制；`failIfUnavailable: false` 和 `credentials` 的 `mode: "mask"` 只能由 user/managed/CLI 设置，防止仓库自我放宽（与 Claude Code 的 managed 语义一致）。
3. **失败语义**：`failIfUnavailable` 默认 true；`onFailure` 取 `fail`（默认）/ `ask`（交互式会话失败后询问一次是否非沙箱执行，非交互一律 fail）。`excludedCommands` 必须走权限层复核，且不能在 `bypass` 之外的模式里放大权限。
4. **旧入口迁移**：

| 现有入口 | 新位置 | 迁移方式 |
|---|---|---|
| `KIANA_SANDBOX_POLICY` | `sandbox.mode` | 保留读取，打印弃用诊断；空串仍表示未设置 |
| `KIANA_SANDBOX` | `sandbox.backend` | 保留读取；`none` 仍为显式逃生舱 |
| `KIANA_BWRAP` | `sandbox.bwrapPath` | 保留读取，优先级低于显式 settings |
| `--permission-mode workspace` | `sandbox.mode` 推导 | 保留；未显式配置 `sandbox.mode` 时按权限模式推导（现有 `setup.rs:152-181` 逻辑不变） |
| `permissions.addDirs` 等 | `sandbox.filesystem.writableRoots` 或继续用 `permissions.*` | 两者合并，不破坏现有配置 |
| `kiana doctor` | `kiana sandbox status` / `/sandbox` | doctor 保留，面板调用同一份探针结果 |

5. **新增 CLI 与面板**：`--sandbox <read-only|workspace-write|danger-full-access>`、`--sandbox-backend <auto / bwrap / landlock / none>`、`--no-sandbox`（等价 danger-full-access，需二次确认）；`/sandbox` 显示当前策略、后端、降级原因、可写根与受保护路径，并允许把选择写入 `.kiana/settings.local.json`。
6. **事件与诊断**：`sandbox.degraded` 必须在启动与每次后端选择时发到会话事件流；`sandbox.status`（策略、后端、能力矩阵）作为 `/sandbox` 与 doctor 的共同数据源，避免 UI 与 CLI 各自解析。

## Kiana 独有能力

1. **relay 监督进程给出确定的执行状态**：`RelayedChild` 在沙箱外先写 `started`、命令结束后写 `exit <code>`，把「已启动但状态未知」从「未执行」中分离出来（`crates/kiana-sandbox/src/relay.rs:1-40`、`parse_status` :148）；`ExecutionStatus::Unconfirmed` 永不自动重试，`BackendUnavailable` 才允许重试（`execution_policy.rs:124`）。Claude Code 与 Codex 的文档都没有等价的「命令是否真的跑过」语义。
2. **shell、MCP stdio 与文件写入共用一套 `ExecutionPolicy`**：`resolve` / `resolve_write_target` / `check_write_path` 对 `bash`、`mcp`、`write`、`edit`、`apply_patch` 给出同一组稳定拒绝码（INVALID_CONFIG / UNKNOWN_TOOL / TOOL_INPUT_MISMATCH / NO_WRITE_PATHS / PATH_UNRESOLVED / READ_ONLY / OUTSIDE_WORKSPACE / PROTECTED_PATH，`execution_policy.rs:340-471`）。Claude Code 的内置文件工具和 MCP 服务器在沙箱外，只受权限规则约束；Codex 的文件系统约束主要跟随命令沙箱。
3. **MCP stdio 子进程进 OS 沙箱**：`spawn_sandboxed_child` 解析真实可执行文件后在沙箱内启动，`ENOEXEC` 时在沙箱内改走 `/bin/sh`，失败不回退无沙箱（`crates/kiana-mcp/src/transports/stdio.rs:604-660`）。Claude Code 明确 MCP 服务器全权运行，Codex 的网络代理也不覆盖 MCP。
4. **`!` 交互式命令与 `execute_bash` 默认走同一份会话沙箱**：`Core::execute_bash` 先过权限引擎，再按会话 `SandboxManager` 构造执行器，而不是重新读环境变量（`mod.rs:4229-4265`）。Claude Code 的 `!` 在多数会话里不沙箱。
5. **Landlock 回退的细粒度设备加固**：可写根不授予 `MAKE_CHAR`/`MAKE_BLOCK`，ABI 5+ 只对标准设备放行 `IOCTL_DEV`，ruleset 每次 spawn 按当下策略重建（`landlock.rs:157`、`:249`、`:290`）。两个参照实现都没有 Landlock 路径。
6. **降级信息结构化且带「失去哪些保护」**：`SandboxDegradation` 暴露期望后端、实际后端与 `unprotected_subpaths`（`lib.rs:114-148`），比「静默降级 + 一句 warning」更有用；当前缺的只是消费者。
7. **策略与可写根热更新**：权限模式或 addDirs 变化后重算执行策略并重建工具定义，正在跑的 run 延迟到安全点刷新（`builtin_tools.rs:18-35`），避免工具继续持有旧 `Arc<ExecutionPolicy>`。
8. **cron 受管脚本的路径约束 + fail-closed**：脚本必须位于受管目录内，绝对路径/`..`/符号链接逃逸被拒绝；后端不可用时不执行（`cron/runner.rs:492`、`:556`）。
9. **`kiana doctor` 的沙箱判定**：把「策略未设置」「策略非法」「策略要求隔离但无后端」「显式关闭」区分成 WARN/FAIL/OK，并给出 bwrap 版本与 Landlock ABI（`doctor.rs:908-1030`），比只报「sandbox unavailable」更可操作。
