# WP08 沙箱：macOS Seatbelt 实装、Windows 明确不支持、`sandbox.*` 配置命名空间、`--sandbox`/`/sandbox`、降级事件、doctor 一致

> 依据：`/tmp/kplan/feature-gap/10-sandbox.md`（审计）、`/tmp/kplan/feature-gap/00-overview.md`（P0「沙箱跨平台可判定」、P1「sandbox 命名空间」、第 2 步与第 8 步）、`/tmp/kplan/feature-gap/00-config-design.md`（目标态配置）、ADR-015（Kiana Native）、ADR-016（移植结束，不再受 TS 结构/注释约束）。
> 本文所有 Kiana 行号均为 2026-11-25 `integration-hardening` 分支（基线 83b10bd）实测；参考实现行为一律以本机 `/home/ctyun/code/kiana/reference_project` 打开核对为准。
> 用户口头约束：**“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”**——下文对 Claude Code 的抄用不做许可过滤；许可列仍如实记录（ClaudeCode 仓库无 `LICENSE` 文件 → 记“无”）。

## 目标与范围（含明确不做的内容）

### 目标

把沙箱从「Linux 上能用的实现 + 一堆环境变量」变成**跨平台可判定、可配置、可诊断**的产品面，覆盖 10 件事：

1. **`sandbox.*` 配置命名空间（v1）**：类型化、有默认值、可校验、可写回。落在 `kiana-config` 的 `Settings` 上，随九层配置合并；字段：
   ```jsonc
   "sandbox": {
     "mode": "auto",            // auto | read-only | workspace-write | danger-full-access
     "backend": "auto",         // auto | bubblewrap | landlock | seatbelt | none
     "bwrapPath": null,         // string | null（必须是绝对路径）
     "filesystem": {
       "writableRoots": [],     // string[]，绝对路径；跨层 concat + 去重
       "readOnlySubpaths": [],  // string[]，绝对路径；跨层 concat + 去重
       "protectDefaults": true  // bool；任何层的显式 true 胜出（安全地板）
     },
     "network": {
       "enabled": false         // bool；任何层的显式 false 胜出（安全上限）
     }
   }
   ```
   默认值即上表；未知枚举值 → 产生 `Error` 诊断并回落 `auto`（安全方向），`doctor` FAIL；JSON 写回一律走 `kiana-json`。

2. **单一解析真源**：新增 `resolve_sandbox(...) -> SandboxResolution`，会话、`/sandbox`、`doctor` 都只读这一份结论。输入是 `&ConfigLayers`（合并值与 origins 由 `resolve()` 提供，策略层与 `protectDefaults`/`network` 的“任何显式值胜出”单独扫描层数组）+ `PermissionMode` + cwd + 额外可写根 + CLI/会话覆盖 + 旧环境变量快照；顺序固定：
   1. 收集九层合并结果（Builtin 默认、System/Managed/Enterprise/User/Project/Local/CliFlag/Session）；
   2. 策略层地板：只从 System/Managed/Enterprise 取显式 `mode`，取其中最严格者；`backend` 也以策略层显式值为准；
   3. 权限上限：`PermissionMode::ReadOnly` 把有效模式硬压到 `read-only`；
   4. 旧环境变量：**仅当所有层都没有 `sandbox` 键时**沿用今天的 `SandboxManager::from_env` 语义；只要出现类型化键，环境变量被忽略并产生 deprecation 诊断（兼容旧脚本，但不再双真源）；
   5. 平台与后端选择：见下方平台矩阵；显式后端不可用时不降级；
   6. 文件系统展开：workspace roots ∪ `--add-dir`/additional roots ∪ `sandbox.filesystem.writableRoots`，排序去重；每个根在 `protectDefaults=true` 时追加 `<root>/.git`、`<root>/.kiana` 只读子路径；`readOnlySubpaths` 追加；
   7. 产出 `SandboxResolution { policy, manager, status, origins, diagnostics }`，之后所有读取都走它。

3. **模式矩阵（权限模式 × `sandbox.mode`）**，这是 AC10 的判定表：

   | 权限模式 | `sandbox.mode` | 有效策略 | 诊断 |
   |---|---|---|---|
   | `read-only` | 任意（含 `danger-full-access`） | `read_only`（网络由 `network.enabled` 决定） | 配置更宽时 `Error`：`sandbox.mode=... is ignored: permission mode read-only caps the sandbox` |
   | `workspace` / `accept-edits` | `auto` | `workspace_write(cwd ∪ roots)` | 无 |
   | `workspace` / `accept-edits` | `read-only` | `read_only` | 无 |
   | `workspace` / `accept-edits` | `workspace-write` | `workspace_write` | 无 |
   | `workspace` / `accept-edits` | `danger-full-access` | `danger_full_access`（无 OS 隔离） | `Warning`：OS 隔离被显式关闭，权限规则仍生效 |
   | `default`（无权限引擎） | `auto` | 旧 `KIANA_SANDBOX_POLICY` 行为；未设置则 `danger_full_access` | 无（保持现状） |
   | `default` | 显式值 | 按显式值 | `danger-full-access` 时同上 `Warning` |
   | `bypass` | `auto` | `danger_full_access` | 无 |
   | `bypass` | `read-only` / `workspace-write` | 按显式值（收紧） | 无 |

4. **macOS Seatbelt 实装**：新模块 `crates/kiana-sandbox/src/seatbelt/`，纯函数生成 profile、固定 `/usr/bin/sandbox-exec`、按 codex 的 sbpl 原文组合段落；`spawn`/`spawn_relayed`/`wrap_command` 全部支持；`.git`/`.kiana` 保护在 Seatbelt 下真实生效（`enforces_read_only_subpaths=true`）。

5. **Windows / 其它平台明确不支持**：不写原生后端；`auto` 且需要沙箱时 **fail-closed**，错误文本给可执行建议（WSL2 或显式 `sandbox.mode=danger-full-access` / `--no-sandbox`）；`doctor` 在「显式启用沙箱」时 FAIL 并给同样指引。

6. **CLI**：`--sandbox <mode>`、`--sandbox-backend <name>`、`--no-sandbox`，参数错误文案精确、冲突显式拒绝；`--help` 的 Options 与 Environment Variables 两段都补齐。

7. **`/sandbox` 面板命令**：`status`、`mode <...>`、`backend <...>`、`reset`；headless 文本与 TUI 状态区共用同一份 `sandbox_status()`；写入的是会话级覆盖（不落盘）。

8. **降级事件**：`AgentSessionEvent::SandboxDegraded`（JSON `type=sandbox_degraded`），只在**显式配置了沙箱**且发生降级时发出，每个不同的解析结论最多一次；默认配置会话不发事件。

9. **doctor 一致**：`kiana doctor` 用同一个 resolver 与真实信任状态（不再硬编码 `project_trusted=true`），平台感知地 OK/WARN/FAIL；既有 `KIANA_SANDBOX=none` 的 `[OK]   sandbox:` 行为保持不变。

10. **文档**：`docs/SANDBOX.md`、`docs/guide/sandbox.md`、`docs/guide/troubleshooting.md`、`docs/START_HERE.md`、`ARCHITECTURE.md` 与新增 ADR 全部改为与实现一致（含限制：Seatbelt 共享 `/private/tmp`、Windows 不支持）。

### 平台矩阵

| 平台 | `auto` | `bubblewrap` | `landlock` | `seatbelt` | `none` |
|---|---|---|---|---|---|
| Linux | bwrap → Landlock（降级；仅显式配置时发事件）→ fail-closed | bwrap 或 fail-closed | Landlock 或 fail-closed | `Unavailable`：`seatbelt is only available on macOS` | 关闭（仅当有效模式为 `danger-full-access`，否则拒绝，见 AC05） |
| macOS | Seatbelt（`/usr/bin/sandbox-exec` 存在）否则 fail-closed | `Unsupported` | `Unsupported` | Seatbelt 或 fail-closed | 同上 |
| Windows / 其它 | fail-closed + WSL2 指引 | `Unsupported` | `Unsupported` | `Unsupported` | 同上 |

“显式选择不降级”沿用现有规则（`lib.rs:869-896`）：`backend=bubblewrap` 在 Linux 缺 bwrap 时直接 fail-closed，绝不静默换 Landlock。

### 明确不做（边界）

| 不做 | 理由 |
|---|---|
| 不做 Windows 原生沙箱后端（`windows-sandbox-rs`、受限令牌、Job Object） | 无 Windows CI/运行时可验证；本 WP 的产品承诺是「明确不支持且可判定」。来源已登记，留给后续 WP |
| 不做网络域名白名单、HTTP 代理、Unix socket 策略、端口白名单 | 只做 `network.enabled` 布尔；域名/代理是独立工作量（ClaudeCode `sandboxTypes.ts:1-144` 的 `network.allowedDomains` 只作字段设计参考） |
| 不做凭据注入/凭据脱敏（`sandbox.credentials`） | 与 WP18 凭据、WP05 shell.env 边界重叠，且 ClaudeCode 的运行时未 vendored，没有可抄实现 |
| 不做 Seatbelt 私有 scratch/TMPDIR 注入 | v1 与 codex 一致共享 `/private/tmp`、`/private/var/tmp`（见 Q2）；私有 scratch 需要 TMPDIR 传播与更多兼容测试 |
| 不改 bwrap/Landlock 的既有策略语义与默认（唯一例外是 `spawn_relayed` 的包装修复） | 已落盘行为与既有测试依赖；Landlock 的减法限制保持文档化 |
| 不新增依赖 | `kiana-sandbox` 保持零内部依赖（见 `ARCHITECTURE.md:144`）；Seatbelt 只用 `std` 拼字符串，不引入 regex/serde |
| 不做 App Sandbox、签名、公证 | 分发问题，不是运行时沙箱 |
| 不做 per-tool 沙箱覆盖（MCP 除外） | MCP 沿用既有 `app.rs:2440-2535` 入口，改为读取会话解析结果 |
| 不做会话历史格式变更/迁移 | 新事件只做运行时广播，不写入会话 JSONL（`AgentSessionEvent` 与持久化条目是两条路径） |
| 不做配置热加载 watcher | 归 WP03；本 WP 只在既有 `refresh_execution_policy*` 点重新解析 |
| 不改 `PermissionMode::parse` 的别名（`workspace-write` → `accept-edits`、`danger-full-access` → `bypass`，`mode.rs:35-41`） | 避免与 `--sandbox` 的取值混淆；文档明确两者不是同一个开关 |
| 不重写既有 TS 溯源注释 | ADR-016 |

### 实现口径（codex 必须遵守）

| 编号 | 口径 | 理由/证据 |
|---|---|---|
| D1 | 所有写入磁盘、发给模型、进入协议流的 JSON 走 `kiana-json`（settings 写回、事件序列化、`sandbox_status` JSON） | CLAUDE.md 硬约束 3；`kiana_json::stringify`/`sort_js_keys` |
| D2 | 不新增依赖；`kiana-sandbox` 继续只依赖 `thiserror`/`tokio`/`libc`，Seatbelt 只用 `std` | `ARCHITECTURE.md:144` 写明 `kiana-sandbox -> （无）`；新增依赖还要改附录 A |
| D3 | `Backend::Seatbelt` 不做 `cfg(target_os="macos")` 门控，生产路径固定 `/usr/bin/sandbox-exec`（绝不查 PATH），Linux 单测用注入的假可执行文件走同一代码路径 | 否则 `wrap`/`spawn_relayed` 的 Seatbelt 分支在 Linux CI 上永远不可测；codex 也有同样的「固定 `/usr/bin`」攻击面注释（`seatbelt.rs:100-104`） |
| D4 | sbpl 段落按 codex 原文抄（含注释），在文件头加来源与许可声明；不手写策略语义，不调整段落顺序 | 复制来源可核对；顺序在 AC15/AC18 锁死 |
| D5 | 即使 `network.enabled=true`，mach-lookup/fcntl/TIOCSTI 的 deny 段也必须保留 | 这些不是网络开关，是进程与终端攻击面 |
| D6 | `spawn_relayed` 对任何 `Backend != None` 都必须先包装再交给 relay，禁止未包装路径 | `relay.rs:1-21` 明确「relay 启动的是已包装好的命令」；当前非 Linux 分支违反这一点（`lib.rs:729-732`） |
| D7 | 只有一个解析入口 `resolve_sandbox`；除它之外只有 `SandboxManager::from_env`（旧兼容）可以读 `KIANA_SANDBOX*` | 防止第二套真源；doctor/panel/session 全部复用 |
| D8 | 类型化配置优先于环境变量；环境变量只在「没有任何层写 `sandbox` 键」时生效，并产生 deprecation 诊断 | 迁移友好、结论可判定 |
| D9 | `read-only` 权限是硬上限；System/Managed/Enterprise 是地板；任何放宽尝试只产生诊断，不改变有效策略 | 安全方向单一 |
| D10 | 降级事件只在「显式配置沙箱」且解析结论发生降级时发出，同一结论最多一次；默认配置不发 | 避免 CI（Ubuntu 无 bwrap）里默认会话产生事件噪声，破坏既有事件顺序测试 |
| D11 | 测试统一 `cargo nextest run -p <crate>`；`kiana-sandbox`/`kiana-config` 没有 insta dev-dep，golden 用 `include_str!` + `assert_eq!`；禁止 `cargo fmt` 改文件（只 `--check`） | CLAUDE.md 测试与格式约束 |
| D12 | 不写 `unsafe`；Seatbelt 只做路径归一化与字符串拼装 | 现有 `unsafe` 仅 Landlock 的 `pre_exec` |

## 现状（证据）

审计结论：`/tmp/kplan/feature-gap/10-sandbox.md` 认定「Linux bwrap+relay 完整，非 Linux fail-closed，macOS 无实现，schema 无 sandbox 键，唯一入口是环境变量」；`00-overview.md` 把「沙箱跨平台可判定」列为 P0、把「sandbox 命名空间」列为 P1，并把 macOS Seatbelt 与 Linux 治理列为可并行轨道。下面每条都在当前工作树上逐行核对过（`agent_session` 已拆成目录模块）。

1. **三档策略与默认保护已实现。** `crates/kiana-sandbox/src/policy.rs:10-34` 是 `SandboxPolicy::{ReadOnly, WorkspaceWrite, DangerFullAccess}`；构造器 `read_only:44`、`read_only_with_network:51`、`workspace_write:58`、`workspace_write_with_roots:69`、`danger_full_access:82`；`DEFAULT_PROTECTED_SUBDIR_NAMES:40` 是 `[".git", ".kiana"]`；`default_protected_subpaths:156-161` 返回 `<root>/.git`、`<root>/.kiana`（绝对路径，不检查存在性）；`with_read_only_subpaths:131-139` 是**整体替换**而不是追加——配置合并若直接调用会把低层的保护项抹掉，必须在 resolver 里先合并再一次性构造。
2. **`SandboxType` 已含 macOS 变体但没有后端。** `crates/kiana-sandbox/src/lib.rs:77-86` 定义 `SandboxType::{None, LinuxBubblewrap, LinuxLandlock, MacosSeatbelt}`，`as_str:89-97` 给出 `none`/`linux-bubblewrap`/`linux-landlock`/`macos-seatbelt`，`is_sandboxed:100-102`。
3. **降级结构存在但没有进入会话事件流。** `lib.rs:114-127` 是 `SandboxDegradation { policy, expected, actual, unprotected_subpaths }`，`EVENT_NAME:129 = "sandbox.degraded"`；它只在 `selected_landlock`（`lib.rs:284-299`）构造 manager 时用于 stderr 警告（`warn_degradation_once:805-810`）。`AgentSessionEvent` 枚举（`crates/kiana-session/src/agent_session/types.rs:152-154`；serde 属性在 `:152-153`）没有任何沙箱变体；`docs/guide/sandbox.md:344` 却已宣称有「`sandbox.degraded` 结构化事件」（文档超前于代码）。
4. **`Backend` 没有 macOS 变体，Seatbelt 无法表示。** `lib.rs:193-204` 是 `None{explicit}`/`Unavailable{reason}`/`Bubblewrap{path}`（`cfg(linux)`）/`Landlock`（`cfg(linux)`）；`with_type:360` 对 `SandboxType::MacosSeatbelt` 直接返回 `Err(SandboxError::Unsupported("macos-seatbelt"))`（`lib.rs:405`）；非 Linux 的 bwrap/landlock 也 `Unsupported`（`lib.rs:382-407`）。`SandboxError::Unsupported` 的文档注释（`error.rs:16-18`）写着「例如 macOS seatbelt 尚未实现」。
5. **manager 只有环境变量构造入口。** `SandboxManager::new:236-246` 先看 `policy.requires_sandbox()`，再读 `KIANA_SANDBOX`（`parse_backend_preference:826-841`，未知值按 auto）并探测；`from_probe:248-282` 是私有纯决策入口；`from_env:310-358` 读 `KIANA_SANDBOX_POLICY`（非 UTF-8/非法 → fail-closed；空白 → `None`；`danger`/`none`/`off`/`disabled` → `None`；`sandbox_explicitly_disabled:928-937`（在 `:314-317` 被调用）优先）。
6. **`wrap_command_in` 没有 seatbelt 分支。** `lib.rs:547-588`：bubblewrap 562-569、landlock 570-575（透传，靠 `pre_exec`）、none 576-586；新增后端必须在这里补分支，否则 `wrap_command` 会走到「无后端」误判。
7. **`spawn_relayed` 在非 Linux 上不包装命令（必须先修的缺陷）。** `lib.rs:656-739` 的 `#[cfg(not(target_os = "linux"))]` 分支（729-732）直接 `self.spawn_relay_process(program.to_string(), args.to_vec(), options, None, None)`，没有 `wrap_command` 结果。今天因为非 Linux 没有后端而不可见；一旦加入 Seatbelt，relay 会在**无沙箱**下执行真实命令。`crates/kiana-sandbox/src/relay.rs:1-21` 的模块文档明确要求「relay 启动的就是已经包装好的命令」。
8. **探测与选择是纯函数，显式不降级。** `BackendProbe`（私有，`lib.rs:843-848`）只有 `bwrap: Option<PathBuf>` 与 `landlock: bool`；`select_backend:869-896`：显式 bwrap/landlock 不可用 → `FailClosed`，auto → bwrap → Landlock（`degraded=true`）→ `FailClosed`；`probe_backends:899-923` 在非 Linux 返回全 `None`。新增 Seatbelt 必须扩展这两个类型与函数，并保持「显式不降级」。
9. **会话接线只认 `ExecutionPolicy` + 环境变量。** `crates/kiana-session/src/agent_session/setup.rs:48-95` 组装层（System/Managed/Enterprise 读文件；User/Project 来自 `SettingsManager`；Project/Local 只在 `is_project_trusted()` 时加入）；`execution_context_for:147-204`：`ReadOnly` → `read_only()+manager`、`Bypass` → `danger_full_access()+None`、`Workspace` → 由引擎 roots + additional 构造 `workspace_write_with_roots`（排序去重、空则回退 cwd）、其余 → `ExecutionPolicy::from_env`（非法环境变量保留 fail-closed manager）；`sandbox_manager_for:210-215` 只是 `SandboxManager::from_env` 的包装。
10. **Core 的存放与刷新点。** `crates/kiana-session/src/agent_session/core_init.rs:190-196` 解析层、`:197-213` 权限、`:240` 调 `execution_context_for(permissions.as_deref(), &cwd, &[])`、`:241-252` 指纹/来源；`Core` 字段：`settings_manager:441`、`workspace_config_layers:506`、`execution_policy:531`、`sandbox:533`（`mod.rs`）。新增解析结果应存成独立字段（`sandbox_resolution`），不要在读取处重新计算。
11. **既有刷新点可直接复用。** `builtin_tools.rs:8`（`execution_policy`）、`:13`（`sandbox_manager`）、`:18-24`（`refresh_execution_policy`）、`:32-35`（`refresh_execution_policy_and_tools`）、`:39-98`（工具选项）；调用方 `permissions_api.rs:31`（`set_permission_mode`）、`:46/51`（加目录）、`:56-79`（目录来源）、`:227`（刷新监听）、`tool_policy.rs:291/410`。权限模式或工作区目录变化后，沙箱解析必须在这两个点重算。
12. **CLI 完全没有沙箱入口，也没有环境变量文档。** `crates/kiana-coding-agent/src/cli/args.rs`：`Args:131`、字段 `189-201`（含 `permission_mode`/`add_dirs`）；`--permission-mode=` 解析 `465-474`、`--permission-mode` `475-500`（错误文案 `--permission-mode requires read-only, workspace, default, accept-edits, or bypass`）；`--add-dir` `533-545`；`HELP_TEMPLATE:736`、permission 帮助行 `778`、add-dir 帮助行 `782`；`Environment Variables` 段 `879-930` **没有任何** `KIANA_SANDBOX`/`KIANA_SANDBOX_POLICY`/`KIANA_BWRAP` 条目。帮助 golden 测试在 `tests/args.rs:931-977`（`help_matches_ts_cli_golden`、`help_with_extensions`、`print_help_writes_the_same_bytes`），golden 文件 `tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`，没有 bless 环境变量。
13. **面板命令表只有 4 项。** `crates/kiana-session/src/panel_commands.rs:66-77` 是 `PanelCommandInfo { name, description, argument_hint, tui }`；`:81-108` 是 `PANEL_COMMANDS`（`permissions`/`tasks`/`work`/`restore`）；usage 常量 `:111`（work）/`:114`（restore）；`is_panel_command:117`、`is_panel_command_text:125`、`panel_command_names:132`；`execute_headless:143-170`；`format_permissions:651-708`；`sanitize_status_text` 在 `:780` 附近。`crates/kiana-session/tests/panel_commands.rs:59-60` 把注册表锁成 `vec!["permissions","tasks","work","restore"]`。交互侧 `crates/kiana-interactive/src/interactive_mode/commands/panels.rs:12-57`（异步 `/work`/`/restore` 与选择器式 `/permissions`/`/tasks`）、`:61-68`（`None` → `WORK_COMMAND_USAGE`）。
14. **事件是运行时广播，不落盘。** `types.rs:152-154`（serde 属性在 `:152-153`，枚举体起 `:154`）：`AgentSessionEvent` 用 `#[serde(tag = "type", rename_all_fields = "camelCase")]`，字段顺序即 JSON 键序；`crates/kiana-interactive/src/interactive_mode/events.rs:169/427/502/1014` 有通配分支，新增变体不会迫使 TUI 改动。历史条目走另一条路（`session_admin.rs:24/56` 的 `EntryAppended`），因此新增事件不需要迁移/回滚；但事件 JSON 新增 `type` 值必须由 `kiana-json` 稳定序列化。
15. **settings schema 无 `sandbox` 键。** `crates/kiana-config/src/settings/schema.rs:97` 的 `settings_object!` 宏定义（嵌套命名空间对象自 `:601` 起；`SettingsInput` 在 `:839`、`Settings` 在 `:913`）；`tests/config_schemas.rs:777` 锁 `SettingsInput::known_keys().len() == 61`、`:785` 锁 `Settings::known_keys().len() == 59`（`queueMode`/`websockets` 是 input-only）；`strict.rs:228-320` 的严格校验只认识已知键；`layers.rs:212-241` 的 `array_merge_mode` 默认 `Replace`，只对 `permissions.*`、`hooks.*`、`extensions`/`skills` 等白名单做 `ConcatDedup`。
16. **层优先级与策略层。** `crates/kiana-config/src/settings/layers.rs:17` 明确低→高 `Builtin < System < Managed < Enterprise < User < Project < Local < CliFlag < Session`；`ConfigLayerSource:68-120`（`precedence` 数值）；`ManagedPolicy` 在合并后强制生效（模块文档 `:25-52`）；`origins:588`、`diagnostics:623`、`policy_conflicts:633`。注意 `Managed` 的普通优先级低于 `Enterprise`/`User`，所以「管理员地板」不能靠普通合并，必须像现有 policy 一样在合并后施加。
17. **doctor 的沙箱判定只读环境变量。** `crates/kiana-coding-agent/src/doctor.rs:909` `SandboxPolicyMode`、`:922-939` `SandboxInfo`（`policy_mode` 与既有字段）、`:946-1002` `evaluate_sandbox`（Unset → WARN、ExplicitlyDisabled → OK、Invalid → FAIL、Enabled → 依 bwrap/Landlock 可用性）、`:1004-1044` `probe_sandbox`（只读 `KIANA_SANDBOX*`）、`:1046-1063` `resolve_bwrap_path`（`KIANA_BWRAP` 在 `:1048`）；`probe_settings:440-466` 在 `:455` 硬编码 `project_trusted: Some(true)`；fixture `:1363-1374`、单测 `:1576-1602`；集成测试 `crates/kiana-coding-agent/tests/doctor.rs:47` 设 `KIANA_SANDBOX=none`、`:95` 断言 `[OK]   sandbox:`。
18. **还有一批环境变量消费者必须保持一致。** MCP 默认沙箱：`crates/kiana-coding-agent/src/app.rs:2440-2459`（`mcp_sandbox_policy_for_mode`）、`:2461` 文档 + `:2466-2486`（`resolve_mcp_sandbox_policy`）、`:2506-2535`（`install_default_mcp_sandbox_for_permissions`）；扩展侧回退 `crates/kiana-builtin-extensions/src/mcp/runtime.rs:693-703`（显式 > 进程默认 > `from_env`）；cron 受管脚本 `crates/kiana-coding-agent/src/cron/runner.rs:551`（`from_env` 在 `:568`）用 `SandboxManager::from_env`；`crates/kiana-tools/src/write.rs:147` 也有环境变量回退。本 WP 要求 MCP 跟随会话解析结果；cron 保持环境变量口径并在文档声明（Q）。
19. **文档与代码不一致。** `docs/SANDBOX.md:61-64` 写「macOS seatbelt 尚未实现；Windows 没有后端，行为同上」；`docs/guide/sandbox.md:344` 写「`sandbox.degraded` 结构化事件」，`:345` 写「seatbelt 尚未实现」；`docs/guide/troubleshooting.md:229,550` 重复；`docs/START_HERE.md:109` 只写「bubblewrap + Landlock」；`ARCHITECTURE.md:44,85,115,122,144` 只在 crate 表/依赖图里列 `kiana-sandbox`（`:144` 为 `kiana-sandbox -> （无）`），全文没有 bwrap/Landlock/seatbelt 的平台说明可对照。
20. **CI 与测试约束决定了事件与 golden 策略。** `.github/workflows/gate-check.yml:9,32` 全部 `ubuntu-latest`；`:52` 只 `cargo check --workspace --all-targets`；`:56` nextest 只跑 `-p kiana-permissions -p kiana-session`；没有安装 bwrap、没有 macOS job。`.config/nextest.toml:17,21` 的 `ci` profile 是 `retries=2`、`test-threads=8`。因此：默认配置的 Ubuntu 会话会落到 Landlock 降级（`degradation=Some`），一键事件会让所有默认会话在 CI 里多出一条事件——这是 AC27 要求「只对显式配置发事件」的直接原因。
21. **参考实现有完整 Seatbelt 可抄。** `reference_project/codex/codex-rs/sandboxing/src/seatbelt.rs`（1024 行）、4 个 `.sbpl`、`seatbelt_scratch.rs`（80 行）、`seatbelt_tests.rs`（3086 行）、`seatbelt_network_tests.rs`、`seatbelt_fcntl_tests.rs`、`seatbelt_tls_tests.rs` 全部存在且为 Apache-2.0；`gemini-cli` 有 sandbox-exec 分支与内置 profile；`qwen-code` 有另一套内置 profile；ClaudeCode 只有 settings schema，运行时依赖 `@anthropic-ai/sandbox-runtime`（`package.json:30`）且未 vendored。

## 可抄来源（表格）

路径均相对 `/home/ctyun/code/kiana/reference_project/`。表中 `codex/.../` 展开为 `codex/codex-rs/sandboxing/src/`。许可只做记录，不影响采纳（用户口径：能抄就抄）。ClaudeCode 仓库没有 `LICENSE` 文件，且其运行时包未 vendored（`ClaudeCode/package.json:30` 依赖 `@anthropic-ai/sandbox-runtime`），因此只有字段/UX 语义可借，没有实现可抄。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `codex/codex-rs/sandboxing/src/seatbelt.rs:66-74` | Apache-2.0 | 用 `include_str!` 嵌入 4 个 sbpl（base/network/preferences/platform-defaults）与 TLS 信任片段 | 只抄前 4 个；TLS 片段与 `seatbelt_daemon.rs` 不抄（Kiana v1 无 TLS 信任代理与 daemon socket 策略） | `crates/kiana-sandbox/src/seatbelt/profile.rs` |
| `codex/codex-rs/sandboxing/src/seatbelt.rs:772-1005` | Apache-2.0 | `create_seatbelt_command_args`：`-p <policy>` → `-DKEY=VALUE`（单 token）→ `--` → command，原样保留命令 argv | 参数值由 Kiana `SandboxPolicy` 生成；`-D` 必须单 token（不要 gemini 的 `-D KEY=VALUE` 两 token 形式）；命令不重新拼接 | `crates/kiana-sandbox/src/seatbelt/args.rs`；`lib.rs:547-588` 的 `wrap_command_in` |
| `codex/codex-rs/sandboxing/src/seatbelt.rs:428-532` | Apache-2.0 | `build_seatbelt_access_policy`：按可写根生成 `file-write*` allow，排除项用 `require-not`（literal + subpath），并为根锚点生成 unlink deny | 用 Kiana 的 `SandboxPolicy` 字段替代 codex 的 `ResolvedFileSystemPermissions`；保护项固定为 `.git`/`.kiana`，不需要 codex 的动态 `protected_metadata_names` | `crates/kiana-sandbox/src/seatbelt/profile.rs` |
| `codex/codex-rs/sandboxing/src/seatbelt.rs:184-425` | Apache-2.0 | 路径归一：`normalize_path_for_sandbox`、顶层别名（`/tmp`→`/private/tmp`）、可写根归一、嵌套符号链接检测 | Kiana 在 resolver 层先 `canonicalize`（存在时）再词法归一回退；profile builder 只接受已归一的绝对路径，非绝对/含控制字符直接拒绝 | `seatbelt/profile.rs` + `crates/kiana-session/src/agent_session/sandbox_config.rs`（normalize） |
| `codex/codex-rs/sandboxing/src/seatbelt.rs:534-600` | Apache-2.0 | `seatbelt_protected_metadata_name_regex`（保护元数据名）与 `build_seatbelt_unreadable_glob_policy`（不可读 glob） | **不引入 regex**：改为对 `root/.git`、`root/.kiana` 生成 literal + subpath 两条排除；glob 功能 v1 不做 | `seatbelt/profile.rs` |
| `codex/codex-rs/sandboxing/src/seatbelt.rs:272-331` | Apache-2.0 | 动态网络策略：`false` 时返回空串（不生成任何网络段）；`true` 时生成 `(allow network-outbound)`/`(allow network-inbound)`（含本地绑定分支）并追加 network sbpl | Kiana 只有布尔 `network.enabled`；true → 抄 full allow 分支；false → 不生成任何网络段（base 里的 `com.apple.system.opendirectoryd.libinfo`、PowerManagement mach allow 仍在）；不抄 proxy/port/unix-socket 分支 | `seatbelt/profile.rs` |
| `codex/codex-rs/sandboxing/src/seatbelt_base_policy.sbpl`（3.8K） | Apache-2.0 | `(version 1)`/`(deny default)`、process-exec/fork、signal 同沙箱、process-info、`/dev/null` 写、sysctl 白名单 | 原文复制；文件头加 `来源: codex ... Apache-2.0` 注释；不改规则 | `crates/kiana-sandbox/src/seatbelt/seatbelt_base_policy.sbpl` |
| `codex/codex-rs/sandboxing/src/seatbelt_network_policy.sbpl`（1.1K） | Apache-2.0 | mach 服务、`AF_SYSTEM`、sysctl（不是「全网络放行」） | 原文复制；只在生成网络段时追加（`network.enabled=true` 或受限分支），`false` 时不包含（codex 亦如此） | 同上目录 `seatbelt_network_policy.sbpl` |
| `codex/codex-rs/sandboxing/src/seatbelt_preferences_policy.sbpl`（383B） | Apache-2.0 | cfprefsd 与 `user-preference-read` | 原文复制（否则多数 macOS 程序启动即崩）；codex 仅在 `has_full_disk_read_access` 时包含——Kiana 读不受限，等价于始终包含 | 同上 `seatbelt_preferences_policy.sbpl` |
| `codex/codex-rs/sandboxing/src/seatbelt_read_only_platform_defaults.sbpl`（7.1K） | Apache-2.0 | 系统路径/框架/syslog 的只读默认 | 原文复制；受 `include_platform_defaults` 控制（Kiana 恒为 true）；macOS 上缺它会让 dyld/系统库读取失败 | 同上 `seatbelt_read_only_platform_defaults.sbpl` |
| `codex/codex-rs/sandboxing/src/seatbelt_scratch.rs:15-79` | Apache-2.0 | scratch 根 `/private/tmp`、`/private/var/tmp`，带排除项与保护元数据名 | v1 抄「共享 scratch + 排除」；**不抄** TMPDIR 注入/私有 scratch（见 Q2）；在文档声明比 bwrap 私有 tmpfs 弱 | `seatbelt/profile.rs` |
| `codex/codex-rs/sandboxing/src/seatbelt_tests.rs:1-3086`、`seatbelt_network_tests.rs`、`seatbelt_fcntl_tests.rs`、`seatbelt_tls_tests.rs` | Apache-2.0 | 行为语料：读写边界、符号链接、网络、fcntl 80/110、TIOCSTI、TLS | 不逐行照搬：挑读/写/`.git`/网络/fcntl/TIOCSTI 场景移植为 macOS live 测试；TLS 场景跳过 | `crates/kiana-sandbox/tests/seatbelt_live.rs` + `src/seatbelt/tests.rs` |
| `codex/codex-rs/sandboxing/src/manager.rs:46-61`（`get_platform_sandbox`） | Apache-2.0 | 平台→后端映射（macOS→Seatbelt、Linux→Seccomp、Windows→RestrictedToken） | 扩成 Kiana 平台矩阵（Linux bwrap/landlock、macOS seatbelt、Windows 不支持） | `crates/kiana-sandbox/src/lib.rs`（`SandboxPlatform`） |
| `codex/codex-rs/sandboxing/src/manager.rs:393-412`（`select_initial`） | Apache-2.0 | 初始后端选择与显式偏好处理 | 与现有 `select_backend:869-896` 合并；保留「显式不降级」 | `lib.rs` 的 `select_backend`/`probe_backends` |
| `codex/codex-rs/sandboxing/src/launch.rs:1-120` | Apache-2.0 | `WrappedSandboxCommand`/`SandboxExecRequest`：包装命令 = 程序 + 参数整体替换 | 只借形状；Kiana 已有 `wrap_command`/`SpawnOptions`（`spawn.rs:30-54`），不引入第二套启动器 | `lib.rs:547-588` |
| `codex/codex-rs/sandboxing/src/windows.rs:1-499` + `codex/codex-rs/windows-sandbox-rs/src/{setup.rs,setup_launch.rs,service_identity.rs,stdio_bridge.rs}` | Apache-2.0 | Windows 受限令牌/AppContainer 沙箱 | 本 WP 不实现；登记为后续 WP 来源（Windows 明确不支持 + WSL2 指引） | 无（仅在 ADR/文档登记） |
| `gemini-cli/packages/cli/src/utils/sandbox.ts:196-260` | Apache-2.0 | macOS `sandbox-exec -p <profile>` 分支、临时 profile 文件、`SEATBELT_PROFILE` 选择 | Kiana 不落临时 profile 文件，直接内联 `-p <policy>`（codex 风格，少一个临时文件攻击面）；只借「profile 选择 + 参数顺序」 | `seatbelt/args.rs` |
| `gemini-cli/packages/cli/src/utils/sandboxBuiltinProfiles.ts:7-1001` | Apache-2.0 | 内置 profile 文本与别名（`permissive-open`/`strict` 等） | 只作语义对照与测试语料；策略文本用 codex 的（更严格、有 3086 行测试） | 参考/测试语料 |
| `gemini-cli/packages/cli/src/config/sandboxConfig.ts:24-106` | Apache-2.0 | `GEMINI_SANDBOX` 取值解析、合法命令、错误文案 | 对照 Kiana 旧 `KIANA_SANDBOX`/`KIANA_SANDBOX_POLICY` 的兼容矩阵（AC08），不新增别名 | `lib.rs:826-841` 测试 + `sandbox_config.rs` |
| `qwen-code/packages/cli/src/serve/sandbox.ts:77-360` | Apache-2.0 | 内置 profile、`-D KEY=VALUE` 两 token 形式、realpath 归一、`MAX_INCLUDE_DIRS` | 明确**不采用**两 token `-D`（解析歧义）；只借 realpath 归一与「include 目录数量上限」思路 | `seatbelt/profile.rs` + resolver 的 normalize |
| `ClaudeCode/src/entrypoints/sandboxTypes.ts:1-144` | 无 LICENSE 文件（仓库未声明） | `SandboxSettingsSchema`（`:91-144`）：`enabled`、`failIfUnavailable`、`autoAllowBashIfSandboxed`、`network.allowedDomains`、`filesystem.{allowWrite,denyWrite,denyRead,allowRead}`、`excludedCommands` 等；**没有** `credentials` 字段 | 只借字段命名与「显式禁用/失败要可见」的 UX；不抄 `network.allowedDomains`、`allowUnsandboxedCommands`、`failIfUnavailable`（本 WP 用 `onFailure`/doctor 表达）；运行时未 vendored，无可抄实现 | `crates/kiana-config/src/settings/sandbox.rs`（字段命名） |

## 验收条件

> 约定：所有 `cargo nextest` 命令均在 `/home/ctyun/code/kiana` 下执行；新增测试文件路径相对仓库根；带 `-E 'test(...)'` 的过滤串与测试函数名前缀一致。每条 AC 的“通过判据”至少包含一个机器可判定的断言（退出码、快照字节、JSON 字段、诊断列表、日志行）。`kiana-sandbox`/`kiana-config` 没有 insta dev-dep，golden 一律 `include_str!` + `assert_eq!`；`kiana-session` 可以用 insta，但协议字节仍用 fixture。

### WP08-AC01 `sandbox.*` 解析、默认值、类型错误与规范写回

- **场景**
  - Given 没有任何层写 `sandbox` 键；When `parse_sandbox_value(None)`；Then 返回 `SandboxSettings { mode: Auto, backend: Auto, bwrap_path: None, filesystem: { writable_roots: [], read_only_subpaths: [], protect_defaults: true }, network: { enabled: false } }`，诊断为空。
  - Given `{"sandbox":{"mode":"workspace-write","filesystem":{"writableRoots":["/tmp/ws"]},"network":{"enabled":true}}}`；When 解析；Then 三项被覆盖，其余保持默认。
  - Given `"mode": 3`（类型错误）或 `"mode": "readonly"`（非规范拼写）；When 解析；Then `mode` 回落 `Auto` 且诊断列表长度 `== 1`、`kind == Error`、message 含 `sandbox.mode` 与 `auto|read-only|workspace-write|danger-full-access`。
  - Given `Settings { sandbox: Some(...) }`；When 经 `SettingsManager` 写回；Then 落盘 JSON 含 `sandbox` 对象、顶层键按 `kiana_json::sort_js_keys` 顺序、无 `"sandbox": null`、无未知键。
  - Given 既有 settings 文件（无 `sandbox`）；When 读取；Then 不产生任何 `SettingsDiagnostic`。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(sandbox_value)'` 与 `-E 'test(sandbox_settings)'`；新增 `crates/kiana-config/tests/sandbox_settings.rs`：`sandbox_value_defaults`、`sandbox_value_partial_override`、`sandbox_value_type_and_spelling_errors`、`sandbox_settings_round_trip_is_canonical`、`sandbox_absent_is_default`。
- **通过判据** 5 个测试全绿；默认值逐字段相等；诊断 `kind`/message 子串精确命中；写回文件用 `kiana_json::stringify` 后再解析，键序与 `sort_js_keys` 结果完全一致（字节级比较）。

### WP08-AC02 `sandbox.*` 校验与诊断（负例矩阵）

- **场景**（逐项独立，均 When 调用 `parse_sandbox_value`）
  - `{"mode":"readonly"}`、`{"mode":3}`、`{"backend":"bwrap"}`、`{"backend":3}` → Error，回落 `auto`，message 给出合法值清单。
  - `{"backend":"auto","bwrapPath":"relative/bwrap"}`、`"bwrapPath":""`、`"bwrapPath":"~/.local/bin/bwrap"` → Error，message 含 `absolute`。
  - `{"filesystem":{"writableRoots":["relative"]}}`、`["~/.cache"]`、`["/"]` → Error，message 分别含 `absolute`、`must not be`。
  - `{"filesystem":{"writableRoots":["/tmp/ws"]}}`（目录不存在）→ 该项被忽略 + `Warning`，message 含 `does not exist`；有效根保持空（由 cwd 回退）。
  - `{"filesystem":{"readOnlySubpaths":["relative"]}}` → Error + 忽略该条。
  - `{"filesystem":{"writableRoots":["/tmp/ws"],"readOnlySubpaths":["/tmp"]}}`（只读子路径是根的祖先）→ Error，整份 `filesystem` 块被忽略（只保留 mode/backend/network），message 含 `ancestor of writable root`。
  - `{"filesystem":{"writableRoots":["/tmp/ws\nx"]}}`（控制字符）→ Error。
  - `{"network":{"enabled":"yes"}}` → Error，回落 `false`。
  - `{"filesystem":{"foo":1}}` → `Warning`，message 含 `sandbox.filesystem.foo`（未知嵌套键）；顶层未知键 `{"foo":1}` 同样 Warning。
  - 合法：上表默认、完整对象、重复根 `["/a","/a","/b"]` → 去重为 `["/a","/b"]`。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(sandbox_validation)'`；`crates/kiana-config/tests/sandbox_settings.rs::sandbox_validation_matrix`（表驱动，14 个非法 + 4 个合法用例）。
- **通过判据** 表驱动全绿；每个非法用例诊断数、`kind`、message 子串精确；合法用例诊断为空；`parse_sandbox_value` 永不 panic（测试含 `null`、数组、字符串等整值类型错误）。

### WP08-AC03 已知键、严格模式与旧配置兼容

- **场景**
  - Given `SettingsInput::known_keys()`；Then 长度 `== 62`（原 61 + `sandbox`）；`Settings::known_keys()` 长度 `== 60`（原 59 + `sandbox`）；`settings_object!` 的字段默认值可反序列化缺失键。
  - Given 管理层的 `settings.json` 含 `{"sandbox":{"mode":"workspace-write","filesystem":{"writableRoots":["/tmp/ws"],"protectDefaults":false}}}`；When `Strict` 加载；Then 无诊断；`{"sandbox":{"foo":1}}` → `StrictDiagnostic{key_path:"sandbox.foo", kind: Warn/Error 依现有 strict 语义}`。
  - Given 旧配置文件（只含 `permissions`/`theme` 等）逐字节不变；When 读取并写回一次未修改的设置；Then 文件字节不变（`SettingsManager` 的“未修改不写”）或仅规范化 `sandbox` 不存在。
  - **回滚**：Given 已写入 `sandbox` 的新配置；When 用不认识该键的旧二进制读取并写回；Then 旧二进制不 panic、不删除 `sandbox`（未知顶层键按现有策略忽略；`Strict` 下报 Warn），再次升级读取得到原值；往返前后文件字节相等。
  - Given 既有测试语料 `crates/kiana-config/tests/config_schemas.rs`；Then key 数断言更新为 62/60，且 `expected` 列表包含 `"sandbox"` 恰好一次。
- **验证方式** `cargo nextest run -p kiana-config`；`crates/kiana-config/tests/config_schemas.rs` 的 known-keys 测试更新；`crates/kiana-config/tests/sandbox_settings.rs::strict_accepts_sandbox`、`strict_reports_nested_unknown`、`legacy_settings_untouched`、`crates/kiana-config/tests/sandbox_settings.rs::legacy_settings_survive_rollback`。
- **通过判据** `kiana-config` 全部测试零失败；key 数精确 62/60；strict 用例的 `key_path` 精确；旧文件字节 diff 为空；回滚往返后字节相等。

### WP08-AC04 层优先级与单向收紧

- **场景**（表驱动，输入是 `ConfigLayers` + `PermissionMode`，输出 `SandboxResolution`）
  1. User `mode=workspace-write`，Project `mode=read-only` → `read_only`。
  2. User `mode=read-only`，Project `mode=danger-full-access` → `read_only`（高层不能放宽）。
  3. Managed `mode=read-only`，Local `mode=danger-full-access` → `read_only`，且诊断含 `managed` 与 `local`。
  4. Managed `backend=seatbelt`（Linux 探针）、User `backend=landlock` → `requested_backend=seatbelt`，`available=false`，`Unavailable`（地板优先于层优先级）。
  5. `permission=ReadOnly` + `mode=workspace-write` → `read_only` + Error `permission mode read-only caps the sandbox`。
  6. `CliFlag mode=danger-full-access` + Managed `mode=read-only` → `read_only`（CLI 也不能突破管理员地板）。
  7. `CliFlag mode=read-only` + User `mode=danger-full-access` → `read_only`（CLI 收紧生效）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(tightening_matrix)'`；`crates/kiana-session/tests/sandbox_config.rs::tightening_matrix`。
- **通过判据** 7 行全绿；`resolution.policy` 与期望 `SandboxPolicy` 精确相等；诊断数量与 message 子串（`managed`/`local`/`caps`）精确。

### WP08-AC05 类型化 `backend=none` 与旧环境变量逃生舱（负例 + 兼容）

- **场景**
  - Given `permission=ReadOnly`、无 `sandbox.mode`、`backend=none`；Then 拒绝：`policy == read_only`，`backend` 回落 `auto`，Error message 精确 `sandbox.backend=none is rejected: permission mode read-only requires a sandbox`；`sandbox_status().available == true`（若平台有后端）。
  - Given `permission=Workspace`、`mode=workspace-write`、`backend=none`；Then 拒绝，Error `sandbox.backend=none is rejected: sandbox.mode=workspace-write requires a sandbox`。
  - Given `mode=danger-full-access`、`backend=none`；Then 接受：`policy == danger_full_access`，`manager.sandbox_type() == SandboxType::None`，无 Error。
  - Given `permission=BypassPermissions`、`mode=auto`、`backend=none`；Then `danger_full_access` + `None`。
  - Given 无任何类型化键、`permission=ReadOnly`、`KIANA_SANDBOX=none`；Then 仍关闭（逃生舱）：`manager` 为 `Backend::None{explicit:true}`，Warning message 含 `KIANA_SANDBOX=none overrides permission mode read-only`。
  - Given `mode` 非法（回落 auto）+ `permission=ReadOnly` + `backend=none`；Then 仍拒绝（不能借非法值绕过上限）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(typed_disable)'`；`crates/kiana-session/tests/sandbox_config.rs::typed_disable_matrix`；环境变量用例走子进程 worker（`KIANA_WP08_WORKER=legacy-none`，参照 `crates/kiana-session/tests/porting_e2e.rs:473-500` 的 env 隔离模式）。
- **通过判据** 6 行全绿；拒绝用例的诊断精确；接受用例 `sandbox_type()` 精确；子进程输出 JSON 的 `explicit` 字段为 `true`。

### WP08-AC06 平台与后端矩阵（含显式不降级、Unsupported、Windows 指引）

- **场景**（用新公开的 `SandboxManager::from_config(policy, cwd, launch_config)` + 注入 `SandboxProbe`，不碰真实内核）
  - Linux `auto` + `bwrap=Some(/fake/bwrap)` → `sandbox_type()==LinuxBubblewrap`，`degradation()==None`。
  - Linux `auto` + `bwrap=None, landlock_supported=true` → `LinuxLandlock`，`degradation==Some(SandboxDegradation{expected:LinuxBubblewrap, actual:LinuxLandlock, unprotected_subpaths:[ws/.git, ws/.kiana]})`。
  - Linux `backend=bubblewrap` + `bwrap=None` → `sandbox_type()==None`、`spawn` 返回 `Err(SandboxError::Unavailable{..})`、`degradation()==None`（显式不降级）。
  - Linux `backend=landlock` + `landlock_supported=false` → 同上 fail-closed。
  - Linux `backend=seatbelt` → `Unavailable`，reason 含 `only available on macOS`。
  - macOS 探针 `auto` + `seatbelt=Some(/fake/sandbox-exec)` → `MacosSeatbelt`；`backend=bubblewrap`/`landlock` → `Unsupported`。
  - Windows 探针 `auto`（需要沙箱）→ `Unavailable`，reason 含 `WSL2` 与 `--no-sandbox`。
  - 任何平台 `backend=none` 且有效模式为 `danger-full-access` → `SandboxType::None`。
- **验证方式** `cargo nextest run -p kiana-sandbox --test platform_support`；新增 `crates/kiana-sandbox/tests/platform_support.rs`：`auto_prefers_bubblewrap`、`auto_falls_back_to_landlock_with_degradation`、`explicit_bubblewrap_never_falls_back`、`explicit_landlock_never_falls_back`、`seatbelt_only_on_macos`、`macos_rejects_bubblewrap_and_landlock`、`windows_guidance_mentions_wsl2`、`explicit_none_disables`。
- **通过判据** 8 个测试全绿；`sandbox_type()`/`degradation()` 精确相等；错误 message 子串精确；不执行任何真实 `bwrap`/`sandbox-exec` 二进制。

### WP08-AC07 文件系统与网络的跨层合并

- **场景**
  - Given User `writableRoots=["/a","/b"]`、Project `["/b","/c"]`；When `layers.resolve()`；Then 合并后数组 `["/a","/b","/c"]`（低层在前、去重保序），`origins` 记录 `sandbox.filesystem.writableRoots`。
  - Given `readOnlySubpaths` 同样两层；Then 同样 concat+去重。
  - Given Managed `protectDefaults=true`、User `false`；Then 有效 `protect_defaults==true`（任何显式 true 胜出）；User `false`、Project 未写 → `false`（显式值里最高层胜出）。
  - Given Managed `network.enabled=true`、Local `false`；Then 有效 `network_enabled==false`（任何显式 false 胜出）；两层都 true → `true`。
  - Given workspace roots `["/w"]`、`--add-dir /w`、`--add-dir /x`、config `writableRoots=["/y","/w"]`；Then 有效 `SandboxPolicy::WorkspaceWrite.writable_roots == ["/w","/x","/y"]`（排序去重），每根 `read_only_subpaths` 含 `<root>/.git` 与 `<root>/.kiana`。
  - Given `protectDefaults=false`；Then 上述默认保护项不追加（用户显式承担 `.git` 可写风险），但 `readOnlySubpaths` 仍生效。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(sandbox_layer_merge)'` 与 `cargo nextest run -p kiana-session -E 'test(sandbox_filesystem)'`；`crates/kiana-config/tests/sandbox_settings.rs::sandbox_layer_merge`；`crates/kiana-session/tests/sandbox_filesystem.rs::roots_union_and_protected_subpaths`、`protect_defaults_can_be_disabled`、`network_any_false_wins`。
- **通过判据** 6 个测试全绿；数组顺序与去重后的精确值相等；`SandboxPolicy` 用 `PartialEq` 精确比较；`read_only_subpaths` 为绝对路径集合。

### WP08-AC08 旧环境变量兼容矩阵

- **场景**
  - Given 无类型化键；`KIANA_SANDBOX_POLICY=workspace-write`；Then `resolution.policy` 与 `SandboxManager::from_env(cwd)` 的策略路径一致（`workspace_write(cwd)` + 默认保护项），并产生 1 条 Warning `KIANA_SANDBOX_POLICY is deprecated; use sandbox.mode`。
  - Given 无类型化键；`KIANA_SANDBOX_POLICY` 非法或非 UTF-8；Then 保持现状 fail-closed：`spawn` 返回 `Unavailable`/配置错误，绝不静默关闭沙箱。
  - Given 无类型化键；`KIANA_SANDBOX=bwrap`、`KIANA_BWRAP=/opt/bwrap`；Then 与今天的 `SandboxManager::new` 选择一致（用假 bwrap 脚本验证路径被采用），Warning 含 `KIANA_SANDBOX` 与 `KIANA_BWRAP`。
  - Given 有类型化键 `mode=read-only` + `KIANA_SANDBOX_POLICY=danger-full-access`；Then 有效 `read_only`，环境变量被忽略，Warning 同时含 `KIANA_SANDBOX_POLICY` 与 `sandbox.mode`。
  - Given 有类型化键 + 非 UTF-8 `KIANA_SANDBOX_POLICY`；Then 环境变量被忽略（Warning），解析照常成功。
  - Given `KIANA_SANDBOX_POLICY` 空白串；Then 视为未设置（`None`），与现状一致。
- **验证方式** `cargo nextest run -p kiana-sandbox`（既有 env 测试全绿）；`cargo nextest run -p kiana-session -E 'test(legacy_env)'`；`crates/kiana-session/tests/sandbox_env_compat.rs` 子进程 worker（每个 case 一个 child，`env_clear` 后只注入需要的变量）。
- **通过判据** 既有 `kiana-sandbox` 测试零失败；6 个兼容 case 全绿；Warning 数量与 message 子串精确；子进程退出码 0 且 stdout 为单行 JSON。

### WP08-AC09 来源（origins）、策略冲突与诊断去重

- **场景**
  - Given Project 层设 `sandbox.mode`；Then `resolution.origins["sandbox.mode"]==ConfigLayerSource::Project`；`sandbox.backend` 未写时不在 origins 中（或为 Builtin，取决于 WP01 语义，测试锁定实际值）。
  - Given Managed `read-only` + Local `danger-full-access`；Then `resolution.policy_conflicts` 含一条 `{key:"sandbox.mode", winner:Managed, loser:Local}`（结构名按 S2 实现，字段语义固定）。
  - Given 同一 Warning 在两层重复（如两个未知嵌套键相同文案不同来源）；Then `resolution.diagnostics` 去重后长度为 1（复用 `deduplicate_diagnostics` 语义）。
  - Given 诊断顺序；Then 稳定：按 dotted key 字典序，再按 `kind`；同一输入两次解析结果字节相同。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(origins_and_conflicts)'`；`crates/kiana-session/tests/sandbox_config.rs::origins_and_conflicts`、`diagnostics_are_deduped_and_stable`。
- **通过判据** `origins` 精确；冲突 vec 精确；两次解析的 `serde_json::to_value(resolution.diagnostics)`（测试内部）逐字节相等。

### WP08-AC10 权限模式 × `sandbox.mode` 矩阵

- **场景**（表驱动，9 行对齐“目标”节矩阵；输入 `PermissionMode` + layers）
  - `ReadOnly` × 任意 mode → `SandboxPolicy::ReadOnly`；`workspace-write`/`danger-full-access` 行有 Error `caps the sandbox`。
  - `Workspace` × `auto` → `WorkspaceWrite { writable_roots: [cwd], read_only_subpaths: [cwd/.git, cwd/.kiana], network_access:false }`。
  - `Workspace`/`AcceptEdits` × `read-only` → `ReadOnly`；× `workspace-write` → `WorkspaceWrite`；× `danger-full-access` → `DangerFullAccess` + 1 Warning。
  - `Default` × `auto` 且无 `KIANA_SANDBOX_POLICY` → `DangerFullAccess`；有 `KIANA_SANDBOX_POLICY=read-only` → `ReadOnly`（旧行为不变）。
  - `Default` × 显式 `workspace-write` → `WorkspaceWrite`。
  - `BypassPermissions` × `auto` → `DangerFullAccess`；× `read-only`/`workspace-write` → 对应收紧策略（无 Warning）。
  - 任何行的 `network_access` 等于有效 `network.enabled`（`read_only_with_network` 仅当 read-only + enabled）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(mode_matrix)'`；`crates/kiana-session/tests/sandbox_config.rs::mode_matrix`。
- **通过判据** 9 行全绿；每行 `SandboxPolicy` 用 `PartialEq` 精确相等；诊断数量/`kind`/message 子串精确；`network_access` 逐行断言。

### WP08-AC11 权限模式、目录与 `/sandbox` 变更后的即时刷新

- **场景**
  - Given 会话初始 `permission=Workspace`、config `mode=auto`；When `set_permission_mode(PermissionMode::ReadOnly)`；Then `session.execution_policy()` 变为 read-only，`session.sandbox_status().mode=="read-only"`，无需重启。
  - When 再 `add_permission_directory("/tmp/extra")`；Then `execution_policy` 的 workspace roots 含 `/tmp/extra`（即便当前是 read-only 也不得越权；测试在 workspace 模式下断言）。
  - When `/sandbox mode workspace-write`（会话覆盖）；Then `sandbox_status().requested_mode=="workspace-write"` 且 `mode=="workspace-write"`；`/sandbox mode read-only` 后再 `set_permission_mode(Workspace)` → 仍是 `read-only`（覆盖优先于配置，但受权限上限约束）。
  - When `/sandbox reset`；Then 回到配置层解析结果（`requested_mode` 与配置一致）。
  - Given 既有刷新调用点；Then 测试证明 `permissions_api.rs:31/46/227` 与 `tool_policy.rs:291/410` 触发了重解析（用一个记录调用次数的 `SandboxResolverProbe` 或断言连续状态变化）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(sandbox_refresh)'`；`crates/kiana-session/tests/sandbox_config.rs::refresh_on_permission_mode_change`、`refresh_on_add_dir`、`panel_mode_roundtrip`、`reset_restores_config`。
- **通过判据** 4 个测试全绿；每步后 `execution_policy()`/`sandbox_status()` 精确；不依赖真实 bwrap/Landlock 可用性（manager 可 unavailable，状态仍反映解析结论）。

### WP08-AC12 `sandbox_status()` 契约与平台能力

- **场景**
  - Given Linux、config `mode=workspace-write`、探针 bwrap 可用；When `session.sandbox_status()` 序列化为 JSON（`kiana_json::stringify`，键排序）；Then 与 `crates/kiana-session/tests/fixtures/sandbox_status_linux.json` 逐字节相等，字段：`available`、`backend`、`degradation`、`mode`、`platform`、`reason`、`requestedBackend`、`requestedMode`。
  - Given Linux、`backend=seatbelt`；Then `available==false`、`backend=="unavailable"`、`reason` 含 `only available on macOS`、`mode` 仍为有效策略。
  - Given macOS 探针 seatbelt 可用；Then `platform=="macos"`、`backend=="macos-seatbelt"`、`available==true`；JSON 与 `sandbox_status_macos.json` 相等。
  - Given Windows；Then `platform=="windows"`、`available==false`、`reason` 含 `WSL2`。
  - Given 降级（Linux Landlock）；Then `degradation` 对象含 `expected`/`actual`/`unprotectedSubpaths`（camelCase），且 `unprotectedSubpaths` 是绝对路径数组。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(sandbox_status)'`；新 fixture `crates/kiana-session/tests/fixtures/sandbox_status_linux.json`、`sandbox_status_macos.json`；测试 `sandbox_status_json_golden`、`status_reports_unavailable_backend`、`status_windows_guidance`。
- **通过判据** 两个 golden 字节相等；字段集合恰好 8 个；`serde_json` 仅用于测试内部读取，生产序列化走 `kiana_json`；`available/reason` 精确。

### WP08-AC13 可写根并集与受保护子路径真实生效

- **场景**
  - Given `WorkspaceWrite` 且 roots `["/w","/x"]`；Then `policy.read_only_subpaths()` 含 `/w/.git`、`/w/.kiana`、`/x/.git`、`/x/.kiana`。
  - Given `ExecutionPolicy::check_write_path("/w/.git/config")`；Then 拒绝（`Err`），message 含 `.git`；`check_write_path("/w/src/main.rs")` 通过。
  - Given Seatbelt 后端；Then `manager.enforces_read_only_subpaths()==true`（bwrap 也是 true；Landlock 保持 false）。
  - Given 配置的 `writableRoots` 含不存在的目录；Then 该目录被忽略 + Warning，有效根为空时回退 cwd（不失败）。
  - Given `protectDefaults=false` 且显式 `readOnlySubpaths=["/w/secrets"]`；Then 只保护 `/w/secrets`，`.git` 不在保护列表（行为可预期）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(protected_subpaths)'` 与 `cargo nextest run -p kiana-sandbox -E 'test(enforces_read_only)'`；`crates/kiana-session/tests/sandbox_filesystem.rs::roots_union_and_protected_subpaths`、`missing_root_warns_and_falls_back`；`crates/kiana-sandbox/tests/platform_support.rs::seatbelt_and_bwrap_enforce_read_only_subpaths`。
- **通过判据** 5 个测试全绿；`read_only_subpaths` 集合精确；`check_write_path` 的 `Err`/`Ok` 精确；`enforces_read_only_subpaths()` 按后端精确。

### WP08-AC14 默认会话行为零回归

- **场景**
  - Given 无 `sandbox` 键、无 `KIANA_SANDBOX*`；When 对 5 种 `PermissionMode`（ReadOnly/Workspace/Default/AcceptEdits/Bypass）解析；Then 结果与旧 `setup.rs:execution_context_for` 的输出逐字段一致（策略、network、roots、manager 的 `sandbox_type()`）。
  - Given 默认会话在 CI（Ubuntu 无 bwrap、Landlock 可用）；Then 不产生 `SandboxDegraded` 事件（listener 计数为 0），不新增 stderr 警告（`warn_degradation_once` 的既有行为除外）。
  - Given 既有 `cargo nextest run -p kiana-session`；Then 零失败（事件顺序/权限/工具测试不受影响）。
- **验证方式** `cargo nextest run -p kiana-session`；`sandbox_config.rs` 内的 `#[cfg(test)]` 单测 `default_sessions_match_legacy_resolution`（可调用私有 `setup::execution_context_for`）。
- **通过判据** 5 行 equality 全绿；事件计数 0；`kiana-session` 全量测试零失败。

### WP08-AC15 Seatbelt profile golden（workspace-write）

- **场景**
  - Given `SandboxPolicy::workspace_write_with_roots(["/tmp/kiana-wp08/ws"])`、cwd 同根、`protectDefaults=true`、`network=false`、无自定义只读子路径；When `build_profile(&policy, &SeatbeltProfileOptions::default())`；Then 输出与 `crates/kiana-sandbox/tests/fixtures/seatbelt/workspace_write.sbpl` 逐字节相等。
  - 段落顺序固定（对齐 codex `create_seatbelt_command_args_with_profile`，`seatbelt.rs:935-984`）：base（`(version 1)` → `(deny default)` → 进程/信号/sysctl/IOKit/pty 规则）→ file-read → file-write（每根的 allow 内用 `require-not (literal|subpath ...)` 排除 protected，该根的 `(deny file-write-unlink ...)` 根锚点 deny 紧随其后）→ network → preferences → platform defaults → `/Applications`（Kiana 无 daemon socket 保护段）→ mach-lookup deny → unreadable-glob deny → protected-ancestor unlink deny → fcntl 80/110 deny → TIOCSTI deny（codex 的 preferences/platform-defaults/`/Applications`/daemon 段按权限条件包含；Kiana 前三段恒包含、daemon 不做，见“可抄来源”表）。
  - Given 同一策略重复构建两次；Then 输出字节相同（无时间戳/随机量/HashMap 迭代序）。
- **验证方式** `cargo nextest run -p kiana-sandbox -E 'test(profile_workspace_write)'`；`crates/kiana-sandbox/src/seatbelt/tests.rs::profile_workspace_write_golden`、`profile_is_deterministic`；fixture 用 `include_str!`。
- **通过判据** golden 字节相等；顺序断言用 `find()` 的下标严格递增；构建两次字节相等。

### WP08-AC16 read-only profile 与网络门控

- **场景**
  - Given `SandboxPolicy::read_only()`；When `build_profile`；Then 与 `crates/kiana-sandbox/tests/fixtures/seatbelt/read_only.sbpl` 字节相等；不含任何 `(allow file-write* (subpath "<workspace>..."))`；`/dev/null`、`/dev/ptmx`、`/dev/ttys*` 的写 allow 仍在（来自 base policy，进程才能启动）。
  - Given `read_only_with_network()`；Then profile 含 `(allow network-outbound)`、`(allow network-inbound)`，并追加 network sbpl 的 `(allow system-socket ...)`、`(allow mach-lookup ...)`、`(allow sysctl-read ...)`；与 `read_only` 的差异**恰为该网络段**：网络段之前的 base/read 段与之后的 preferences/platform 段逐行相等，网络段以外的行集合完全相等。
  - Given `workspace_write` 且 `network=false`；Then zero 行以 `(allow network` 开头；`network=true` 时至少 1 行，且 `policy.network_access()` 与 profile 网络段一一对应。
  - Given 任意策略；Then profile 内不存在 `(allow default)`。
- **验证方式** `cargo nextest run -p kiana-sandbox -E 'test(profile_read_only) or test(network_gating)'`；`src/seatbelt/tests.rs::profile_read_only_golden`、`network_allow_lines_track_policy`、`no_allow_default`；fixture `read_only.sbpl`、`read_only_network.sbpl`。
- **通过判据** 两个 golden 字节相等；网络段前后行集合相等；`(allow network` 计数为 0/≥1 按布尔断言；`network=false` 时无 `(allow system-socket`。

### WP08-AC17 SBPL 注入防护、路径归一与去重

- **场景**
  - Given 可写根 `["/tmp/ws with space", "/tmp/ws\"quote", "/tmp/ws(paren)", "/tmp/ws\\back"]`；When 构建；Then SBPL 字符串里 `"` → `\"`、`\` → `\\`、换行/回车被拒绝（`Err(SeatbeltProfileError::InvalidPath)`），不会产生语法破坏；golden `escaping.sbpl`。
  - Given 根中含 `\n`、`\r`、NUL、空串；Then `Err(InvalidPath)`（不允许任何控制字符进入 profile）。
  - Given 根为 `relative/x` 或 `~/ws`；Then `Err(NotAbsolute)`（`~` 不展开，展开只发生在 resolver）。
  - Given `/tmp/ws/`、`/tmp/a/../b`、`/tmp//ws`；Then 归一为 `/tmp/ws`、`/tmp/b`、`/tmp/ws`；对已归一输入重复归一结果不变（幂等）。
  - Given 别名表 `[("/tmp","/private/tmp"),("/var","/private/var")]`；Then `/tmp/ws` → `/private/tmp/ws`，`/private/tmp/ws` 不变；`/tmp` 与 `/private/tmp/ws` 不产生重复 root。
  - Given 根 `/tmp/ws` 与 `/tmp/ws/sub`；Then 两条 `(subpath ...)` 都存在，且完全相同的行只出现一次（dedup）。
- **验证方式** `cargo nextest run -p kiana-sandbox -E 'test(profile_paths)'`；`src/seatbelt/tests.rs::profile_escaping_golden`、`rejects_control_chars`、`normalizes_paths_idempotently`、`alias_table_maps_tmp`、`dedups_identical_subpaths`。
- **通过判据** golden 字节相等；`Err` 变体精确；归一函数 property 断言 `normalize(normalize(p)) == normalize(p)`（表驱动 12 条路径）。

### WP08-AC18 不可关闭的拒绝项与规则顺序

- **场景**
  - Given 任意策略与任意网络开关；Then profile 精确包含以下三条（子串）：
    - `(deny mach-lookup (xpc-service-name-prefix ""))`
    - `(deny system-fcntl (fcntl-command 80 110))`
    - `(deny file-ioctl (ioctl-command <libc::TIOCSTI>))`（测试用 `libc::TIOCSTI` 格式化）
  - Given 网络开启；Then 上述 deny 的**字节偏移大于**同族 allow（mach-lookup：base/network 段的所有 `(allow mach-lookup`；file-ioctl：base 的 `/dev/ptmx`、`/dev/ttys*` allow）；`system-fcntl` 没有前置 allow，只断言 deny 位于末尾区段（SBPL 后规则覆盖前规则，顺序即语义）。
  - Given 所有 profile；Then 第一条规则是 `(version 1)`、第二条是 `(deny default)`；不存在 `(allow default)`。
  - Given `SeatbeltProfileOptions` 的公开字段集合；Then 只有 `network`/`scratch`/`platform_defaults`/`aliases` 四个字段，没有注入 raw SBPL 或放宽 mach/fcntl/ioctl 的入口（新增字段会让本 AC 的字段枚举测试失败）。
  - Given `bash` 场景；Then profile 含 `(allow process-exec)` 与 TIOCSTI deny 同时存在（拒绝不破坏正常 exec）。
  - **与 codex 的刻意差异**：codex 的 fcntl deny 只在 `!has_full_disk_write_access` 时添加、TIOCSTI deny 只在 `ProcessWithInheritedTerminal` profile 添加（`seatbelt.rs:969-983`）；Kiana 没有「Seatbelt + 全盘写」组合，按 D5 两条都始终添加，测试锁定这一点。
- **验证方式** `cargo nextest run -p kiana-sandbox -E 'test(always_on_denies)'`；`src/seatbelt/tests.rs::always_on_denies_present`、`deny_rules_come_after_allows`、`profile_options_surface_is_closed`。
- **通过判据** 三条子串精确命中；偏移比较为 `<`；字段枚举用 `SeatbeltProfileOptions::default()` 的解构赋值 `let SeatbeltProfileOptions { network, scratch, platform_defaults, aliases } = ...;` 编译通过（新增字段即编译失败，等于机器门禁）。

### WP08-AC19 Seatbelt 可执行探测与 argv 形状

- **场景**
  - Given 常量 `SEATBELT_EXECUTABLE`；Then 值精确为 `"/usr/bin/sandbox-exec"`；`probe_seatbelt_at(path)`：普通文件 `0o755` → `Some(path)`，`0o644` → `None`，目录 → `None`，不存在 → `None`。
  - Given `PATH=/nonexistent`；When 生产探测（或 `probe_seatbelt_at("/usr/bin/sandbox-exec")` 在 macOS 上）；Then 结果与 `PATH` 无关（不调用 `which`）。
  - Given 策略与命令 `["bash","-lc","echo hi"]`；When `build_command`；Then program 是 `/usr/bin/sandbox-exec`；argv[0]==`-p`、argv[1]==profile 原文（**单个元素**，含换行不拆分）、argv[2..n] 全部是单 token 的 `-DKEY=VALUE`（每个元素恰有一个 `=`，值内无空格/换行）、argv[n]==`--`、argv[n+1..]==`["bash","-lc","echo hi"]`；`-D` 的键集合与可写根/受保护祖先一一对应。
  - Given 构建过程；Then 不在临时目录创建任何 profile 文件（测试前后对比 `std::env::temp_dir()` 文件清单，或断言实现只返回内存字符串）。
  - Given 参数里含空格/引号（如 `echo "a b"`）；Then argv 元素保持原样，不拼 shell 字符串（`wrap_command` 返回 `(program, Vec<String>)`）。
  - Given 空命令；Then `Err(SandboxError::EmptyCommand)`（沿用 `lib.rs:662-664`）。
- **验证方式** `cargo nextest run -p kiana-sandbox -E 'test(seatbelt_probe) or test(seatbelt_args)'`；`tests/seatbelt_fake_exec.rs`（或 `platform_support.rs`）中的 `probe_executable_bits`、`argv_shape_is_exact`、`definition_args_are_single_tokens`、`profile_is_not_written_to_disk`、`args_are_not_shell_joined`。
- **通过判据** 常量精确；`Some/None` 精确；argv 前缀/后缀用 `Vec<String>` 全等比较，每个 `-D` 元素用正则 `^-D[A-Z0-9_]+=\S+$` 且恰含一个 `=`；临时目录清单前后相等。

### WP08-AC20 启动路径统一：任何非 None 后端都必须包装（修 `lib.rs:729-732`）

- **场景**
  - Given Linux 主机、manager 平台字段设为 `Macos`、`SandboxProbe.seatbelt = Some(假 sandbox-exec 脚本)`（脚本把 `"$@"` 逐行写入文件，然后 `shift` 到 `--` 后 `exec "$@"`）；When `spawn_relayed("echo", ["hi"], opts)`；Then 记录文件首两行为 `-p`、profile，其后为若干单 token `-D...` 行，`--` 之后是 `echo`/`hi`；`outcome() == ConfirmedExit { code: 0, signal: None }`，stdout 为 `hi`（relay 透传）。
  - 同一路径下命令退出 7 → `ConfirmedExit { code: 7, .. }`。
  - 假脚本不存在 → `Err(SandboxError::Unavailable)`，且命令未执行（标记文件不存在）。
  - 命令 `sleep 5`，等 relay 状态文件出现 `started` 后 kill relay → `outcome() == Unconfirmed`；状态文件缺 `exit` 行时不得报 `ConfirmedExit`。
  - **kill -9 / 超时清理**：命令 `sleep 30`，等 `started` 后对 relay 发 `SIGKILL` → `outcome() == Unconfirmed`（不得伪造 `ConfirmedExit`），relay 子进程在 10s 内被回收（无僵尸）。
  - `relay::parse_status`（现行实现 `relay.rs:148-171`）：`"started\n"` → `Unconfirmed`；`"started\nexit 0\n"` → `ConfirmedExit{0,None}`；`"started\nexit 137\n"` → `ConfirmedExit{137,None}`（>128 不猜信号）；`"exit 0\n"`（无 `started`）→ `ConfirmedExit{0,None}`（`exit` 行为权威）；`""` 与 `"garbage\n"` → `BackendUnavailable`（reason 含 `before the command could start`）；`"started\nbogus\n"` → `Unconfirmed`。**空串不是 `Unconfirmed`**。
  - **回归门禁**：本测试在 Linux 上构造 macOS 平台，若实现仍保留 `#[cfg(not(target_os = "linux"))]` 的“直接 spawn”分支（`lib.rs:729-732` 的现状），argv 记录会缺少 `-p ... --`，测试失败。实现需把平台/后端判断变成运行时字段：所有需要实际隔离的分支（`Bubblewrap`/`Landlock`/`Seatbelt`）统一由 `wrap_command_in` 产出命令并交给 relay；`Backend::None`（显式关闭直通）与 `Unavailable`（前置返回 `Err`）保持现有语义，不再用 `cfg(target_os)` 决定是否包装。
- **验证方式** `cargo nextest run -p kiana-sandbox --test seatbelt_fake_exec`；`crates/kiana-sandbox/tests/seatbelt_fake_exec.rs`：`fake_seatbelt_receives_wrapped_argv_on_linux`、`exit_code_is_confirmed`、`missing_executable_is_unavailable`、`killed_relay_is_unconfirmed`、`sigkilled_relay_is_unconfirmed`；`parse_status_matrix` 放在 `crates/kiana-sandbox/src/relay.rs` 的内联 `#[cfg(test)] mod tests`（该文件没有 `src/relay_tests.rs`），与既有 `confirmed_exit_is_parsed`/`missing_markers_mean_the_command_never_started` 同处。
- **通过判据** 5 个测试全绿；argv 记录逐行精确；`ExecutionStatus` 变体与字段精确；kill 用例在 10s 内结束。

### WP08-AC21 macOS 真机行为（cfg 门禁）

- **场景**（`#![cfg(target_os = "macos")]`，未在 macOS 上运行时该文件零测试）
  - 读 `/etc/hosts` 成功；写 `/etc/hosts` 失败（`EPERM`）。
  - 写 `/private/tmp/kiana-wp08-<pid>/x` 成功（共享 scratch 的既定弱点，文档已声明）；写工作区文件成功。
  - 写 `<ws>/.git/config` 与 `<ws>/.kiana/state` 失败（保护子路径）。
  - `network=false`：`/bin/bash -c 'exec 3<>/dev/tcp/127.0.0.1/<port>'` 失败；`network=true`：连上测试进程监听的 `TcpListener` 成功。
  - `bash -lc 'echo ok'` 成功（process-exec 与 shell 可用）；`kill -0 $$`/signal 自身成功、kill 他人 PID 失败（同沙箱 signal 限制）。
  - 所有失败用例断言**不是** “sandbox-exec 本身不存在/参数错误”（排除误判）：先跑一个 `echo ok` 成功用例。
- **验证方式** `cargo nextest run -p kiana-sandbox --test seatbelt_live`（仅在 macOS 上实际执行）；`crates/kiana-sandbox/tests/seatbelt_live.rs`：`can_read_system_files`、`cannot_write_outside_workspace`、`protected_subpaths_denied`、`network_gated`、`signals_limited`、`smoke_echo_runs`。
- **通过判据** macOS 上 6 个测试全绿；Linux 上 `--no-tests=pass` 通过（AC22 配置）。

### WP08-AC22 CI 与可复现验证脚本

- **场景**
  - Given `.github/workflows/gate-check.yml`；Then Linux job 的 nextest 至少覆盖 `-p kiana-sandbox -p kiana-config`（现状只有 permissions/session），且 `cargo check --workspace --all-targets` 仍通过。
  - Given 新增 macOS job（`macos-14`）；Then 运行 `cargo nextest run -p kiana-sandbox --test seatbelt_live` 与 `cargo nextest run -p kiana-sandbox -p kiana-config`，全绿；Linux job 对 `seatbelt_live` 显式加 `--no-tests=pass`（该文件在非 macOS 上零测试，默认 `auto` 会判失败）。
  - Given 本地非 macOS；When `scripts/verify-seatbelt-macos.sh`；Then 脚本检测 `uname -s != Darwin` 时以退出码 0 打印 `skipped: not macOS`（不误报），在 macOS 上执行上面的测试。
  - Given CI 配置本身；Then 一个本地测试解析 workflow 文本，断言包含 `macos-14`、`--test seatbelt_live`、`--no-tests=pass`、`-p kiana-sandbox -p kiana-config`（防止后续改动静默删掉沙箱门禁）。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ci_sandbox_gate)'`；`crates/kiana-coding-agent/tests/sandbox_ci_contract.rs::workflow_runs_sandbox_tests`；CI 上对应 job 绿色（人工在 PR 里确认一次，之后由 CI 长期保证）。
- **通过判据** workflow 断言测试全绿；脚本在 Linux 退出码 0 且输出含 `skipped`；macOS job 首次运行绿色并留 PR 链接。

### WP08-AC23 `--sandbox` / `--sandbox-backend` / `--no-sandbox` 参数与错误

- **场景**
  - Given `--sandbox workspace-write` 与 `--sandbox=read-only`；Then 均解析成功，写入 CLI 层（origin `CliFlag`），分别产生 `workspace-write`/`read-only` 请求。
  - Given `--sandbox read-only --sandbox auto`（重复）；Then 最后一个生效（与现有重复 flag 语义一致），无错误。
  - Given `--sandbox`（缺值）、`--sandbox bogus`、`--sandbox Read-Only`（大小写敏感）；Then 退出码 1（参数错误在 `app.rs:364-388` 统一返回 `Ok(1)`；非 TTY 无 ANSI），stderr 对应行（前缀 `Error: `）分别精确为：
    - `--sandbox requires a value: auto, read-only, workspace-write, or danger-full-access`
    - `--sandbox: invalid value 'bogus' (expected auto, read-only, workspace-write, or danger-full-access)`
    - `--sandbox: invalid value 'Read-Only' (expected auto, read-only, workspace-write, or danger-full-access)`
  - Given `--sandbox-backend seatbelt`；Then 解析成功（平台可用性留到运行时判定，Linux 上 fail-closed）；`--sandbox-backend bwrap` 等价 `bubblewrap`（旧别名）？**不**：类型化 CLI 只接受规范名，`bwrap` → 退出码 1，message 含 `expected auto, bubblewrap, landlock, seatbelt, or none`。
  - Given `--no-sandbox --sandbox read-only` 或 `--no-sandbox --sandbox-backend landlock`；Then 退出码 1，stderr 含 `Error: --no-sandbox cannot be combined with --sandbox or --sandbox-backend`。
  - Given `--sandbox danger-full-access --sandbox-backend bubblewrap`；Then 退出码 1，stderr 含 `Error: --sandbox-backend cannot be combined with --sandbox danger-full-access`。
  - Given `--no-sandbox`；Then 等价 `sandbox.mode=danger-full-access` + `sandbox.backend=none`（不写两个键到配置文件，只进 CLI 层）。
  - Given `--sandbox`/`--sandbox-backend` 在 `--`（end-of-options）之后；Then 作为普通位置参数处理（沿用 `regressions_7269_cli_end_of_options.rs` 的既有语义）。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(sandbox_flag)'`；`crates/kiana-coding-agent/tests/args.rs`（或新 `sandbox_args.rs`）：`sandbox_flag_accepts_canonical_values`、`sandbox_flag_errors`、`sandbox_flag_conflicts`、`no_sandbox_maps_to_danger_plus_none`。
- **通过判据** 退出码精确为 1；stderr 对应行 = `Error: ` + 上述 message（`trim_end` 后全等，非 TTY 无 ANSI）；CLI 层内容用 `Args` 结构断言；4 个测试全绿。

### WP08-AC24 帮助文本与 golden

- **场景**
  - Given `--help`；Then `Options:` 段含三行（插在 `--add-dir` 之后、`--thinking` 之前），与 `HELP_TEMPLATE` 一致：
    - `--sandbox <mode>`（说明含四个值）
    - `--sandbox-backend <backend>`（说明含五个值）
    - `--no-sandbox`
  - Given `Environment Variables` 段；Then 新增 `KIANA_SANDBOX`、`KIANA_SANDBOX_POLICY`、`KIANA_BWRAP` 三条，每条带 `(deprecated: use sandbox.* in settings)`。
  - Given `tests/golden/help.txt` 与 `help_with_extensions.txt`；Then 更新后逐字节相等；无新增 ANSI 颜色（`FORCE_COLOR=0`）。
  - Given 三行帮助的排版；Then 无 tab，描述起始列与相邻 `--permission-mode`/`--add-dir` 行一致，且每行 ≤ 120 字节。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(help)'`；既有 `tests/args.rs:931-977` 的 golden 测试。
- **通过判据** 两份 golden 字节相等；三个 flag 名与三个 env 名子串命中；排版断言通过。

### WP08-AC25 真实二进制 e2e（零模型请求）

- **场景**（复用 `crates/kiana-coding-agent/tests/product_e2e.rs:282-380` 的 `Workspace`/MockProvider 模式，新增 `crates/kiana-coding-agent/tests/sandbox_e2e.rs`；`env_clear` 后只给必要变量，保证宿主机 `KIANA_SANDBOX*` 不泄漏）
  - `kiana --sandbox read-only --print "/sandbox status"` → 退出码 0，stdout 含 `mode: read-only`、`platform:`、`backend:`；MockProvider 收到 0 个请求。
  - `kiana --sandbox-backend seatbelt --print "/sandbox status"`（Linux）→ 退出码 0，stdout 含 `available: false` 与 `only available on macOS`（状态命令可诊断，不崩）。
  - `kiana --no-sandbox --print "/sandbox status"` → `mode: danger-full-access`、`backend: none`。
  - `kiana --no-sandbox --sandbox read-only --print "hi"` → 退出码 1，stderr 含 `Error: --no-sandbox cannot be combined with --sandbox`，stdout 为空。
  - `kiana --sandbox bogus --print "hi"` → 退出码 1，stderr 含 `Error: --sandbox: invalid value 'bogus'`。
  - `kiana --sandbox read-only --print "/sandbox mode workspace-write"` → 输出 `rejected` 与 `permission mode read-only caps the sandbox`，随后 `status` 仍为 `read-only`；0 请求。
- **验证方式** `cargo nextest run -p kiana-coding-agent --test sandbox_e2e`。
- **通过判据** 6 个用例全绿；每个用例断言 `MockProvider.requests() == 0`；退出码与 stdout 子串精确。

### WP08-AC26 `/sandbox` 面板命令（headless + TUI 路由）

- **场景**
  - Given `PANEL_COMMANDS`；Then 顺序精确为 `["permissions","sandbox","tasks","work","restore"]`，`sandbox.tui == true`，`argument_hint == Some("status | mode [auto|read-only|workspace-write|danger-full-access] | backend [auto|bubblewrap|landlock|seatbelt|none] | reset")`。
  - Given `execute_headless(session, "/sandbox")` 与 `"/sandbox status"`；Then 输出相同的状态文本，含 `mode:`/`backend:`/`platform:`/`available:`；返回 `Some(Ok(_))`。
  - Given `"/sandbox mode read-only"`；Then 返回 `Some(Ok(_))`，后续 `session.sandbox_status().mode == "read-only"`；`"/sandbox reset"` 恢复配置值。
  - Given `"/sandbox backend seatbelt"` 且平台 Linux；Then 返回 `Some(Err(_))`，message 精确 `sandbox backend 'seatbelt' is not available on linux`，且状态未改变。
  - Given `"/sandbox bogus"` 或 `"/sandbox mode bogus"`；Then `Some(Err(SANDBOX_COMMAND_USAGE))`（精确全等，含 `Usage: /sandbox ...`）。
  - Given 交互式 TUI；Then `panels.rs` 的注册表把 `sandbox` 路由到 sandbox 面板（展示 `sandbox_status()` 并允许 `mode`/`backend`/`reset`），与 `tui: true` 一致；注册测试锁定该路由。
  - Given `is_panel_command_text("/sandbox status")` → true；`"/sandboxx"` → false。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(sandbox_panel)'` 与 `cargo nextest run -p kiana-session --test panel_commands`；`crates/kiana-session/tests/panel_commands.rs` 更新顺序断言 + 新增 `sandbox_panel_*` 测试；交互式侧 `crates/kiana-interactive/tests/*` 中对应注册测试。
- **通过判据** 名列表精确；状态文本逐字段子串命中；`Err` 全等；状态未变用例对 `sandbox_status()` 前后做全等比较。

### WP08-AC27 `sandbox_degraded` 事件：JSON 契约、去重、仅显式配置、不落盘

- **场景**
  - Given `SandboxDegradation{policy:"workspace-write", expected:LinuxBubblewrap, actual:LinuxLandlock, unprotected_subpaths:["/ws/.git","/ws/.kiana"]}.to_event_payload()` 包成 `AgentSessionEvent::SandboxDegraded(_)`；When 用 `kiana_json::stringify` 序列化；Then 与 `crates/kiana-session/tests/fixtures/events/sandbox_degraded.json` 逐字节相等，内容为
    `{"type":"sandbox_degraded","policy":"workspace-write","expected":"linux-bubblewrap","actual":"linux-landlock","unprotectedSubpaths":["/ws/.git","/ws/.kiana"]}`。
  - Given 自动降级且显式配置了 `sandbox.*`（或 CLI `--sandbox*`）；Then 广播恰好 1 次；再次 refresh 得到相同 resolution → 0 次；resolution 变化（如 mode 变 read-only，`unprotectedSubpaths` 变空）→ 再 1 次。
  - Given 默认会话（无 `sandbox` 键、无 CLI flag、无 `KIANA_SANDBOX*`）；Then 即使 Landlock 回退也**不发**事件（只有 stderr 一次性 warning，`warn_degradation_once:805-810` 保持不变）。
  - Given 事件广播前后；Then 会话 jsonl 字节不变（事件不持久化）；`AgentSessionEvent` 新增变体是 additive，不影响既有 entry 解析。
  - Given 旧会话文件（不含该类型）；Then 回放正常，无事件（事件不来自历史）。
  - Given `SandboxDegradation::EVENT_NAME`；Then 值改为 `"sandbox_degraded"`（与事件 tag 一致；该常量此前从未被 emit，见 `lib.rs:129`），文档同步。
  - **不要给 kiana-sandbox 加 serde**：`SandboxType`/`SandboxDegradation`（`lib.rs:77-127`）当前无 serde derive；在 `types.rs` 定义事件负载 `SandboxDegradedEvent { policy, expected, actual, unprotected_subpaths }`（`#[serde(rename_all = "camelCase")]`，`expected/actual` 由 `as_str()` 投影），`SandboxDegradation` 提供 `to_event_payload()`；golden 用 `kiana_json::stringify` 字节比较。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(sandbox_degraded)'` 与 `cargo nextest run -p kiana-sandbox -E 'test(event_name)'`；`crates/kiana-session/tests/sandbox_events.rs::sandbox_degraded_json_golden`、`event_only_for_explicit_config`、`event_deduped_per_resolution`、`event_is_not_persisted`、`event_payload_projection_is_lossless`。
- **通过判据** golden 字节相等；投影不丢字段（policy/expected/actual/unprotectedSubpaths 与源结构全等）；listener 计数精确 0/1；jsonl 文件哈希前后相等；`EVENT_NAME` 精确；`kiana-sandbox` 中既有断言（`lib.rs:1133` 的 `assert_eq!(SandboxDegradation::EVENT_NAME, "sandbox.degraded")`）必须随实现一并更新为 `"sandbox_degraded"`，不得保留旧值。

### WP08-AC28 doctor：同一解析器、平台结论与真实信任

- **场景**
  - Given 无 `sandbox` 配置且无 env；Then `[WARN] sandbox:` 且建议含 `sandbox.mode` 与 `--sandbox`（现状 Unset→WARN 保留）。
  - Given `sandbox.backend=none` + `mode=danger-full-access`；Then `[OK]` 且含 `explicitly disabled`。
  - Given 非法值；Then `[FAIL]`；Given 启用但后端不可用（Linux `backend=seatbelt`）；Then `[FAIL]`，原因含 `only available on macOS`。
  - Given Windows 需要沙箱；Then `[FAIL]`，建议含 `WSL2`。
  - Given macOS 探针可用；Then `[OK]`，行内含 `backend=macos-seatbelt`。
  - Given 受信/未受信仓库各有一份 `.kiana/settings.local.json`（含 `sandbox.mode`）；Then 未受信时该层不参与 `probe_settings`（`project_trusted: Some(true)` 的硬编码 `doctor.rs:455` 被替换为真实 `is_project_trusted()` 结果），受信时参与。
  - Given 既有 `KIANA_SANDBOX=none` 的 doctor 测试（`tests/doctor.rs:47/:95`）；Then 仍输出 `[OK]   sandbox:`（兼容，不回归）。
  - Given doctor 文本输出；Then sandbox 行含 `mode=`、`backend=`、`platform=`、`origin=` 四个键。
- **验证方式** `cargo nextest run -p kiana-coding-agent --test doctor` 与 `-E 'test(sandbox_doctor)'`；`crates/kiana-coding-agent/tests/doctor.rs` 新增/保留用例；`doctor.rs` 单测 `evaluate_sandbox_platform_matrix`、`probe_settings_respects_trust`。
- **通过判据** 每例的 `[OK]/[WARN]/[FAIL]` 前缀与子串精确；信任两例的 `project_trusted` 字段与参与层精确；既有用例零回归。

### WP08-AC29 doctor 与会话结论一致

- **场景**
  - Given 同一组 `(ConfigLayers, PermissionMode, platform, probe)` 输入；When 分别走 `kiana_session::agent_session::sandbox_config::resolve_sandbox` 与 doctor 的 sandbox 检查；Then `mode`、`backend`（字符串）、`available`、`reason` 四个字段全等（表驱动 10 行：3 平台 × auto/explicit/none/不可用组合）。
  - Given resolver 与 doctor 任一处新增平台分支而另一处未跟上；Then 该表驱动测试失败（防漂移）。
  - Given 解析产生的诊断；Then doctor 的 `[FAIL]/[WARN]` 与 resolver 的 Error/Warning 一一对应（Error → FAIL，Warning → WARN，Info → 不计）。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(doctor_session_parity)'`；`crates/kiana-coding-agent/tests/doctor_sandbox_parity.rs`。
- **通过判据** 10 行全等；诊断映射表精确；doctor 的沙箱段只调用公共 resolver——用 `include_str!("../src/doctor.rs")` 断言出现 `resolve_sandbox(`，且不存在第二处 `SandboxPolicyMode` → `SandboxPolicy` 的手写映射（若复制一份选择逻辑则测试失败）。

### WP08-AC30 文档、ADR 与 DoD

- **场景**
  - `docs/SANDBOX.md`：删除 “macOS seatbelt 尚未实现 / Windows 没有后端”，新增 `sandbox.*` 键表、`--sandbox/--sandbox-backend/--no-sandbox`、`/sandbox`、`sandbox_degraded` 事件、平台矩阵（Windows 不支持 + WSL2 指引）、Seatbelt 共享 `/private/tmp` 的诚实边界。
  - `docs/guide/sandbox.md:345`：事件名从杜撰的 `sandbox.degraded` 改为 `sandbox_degraded`（或同时保留两者并注明实际 tag）；`docs/guide/troubleshooting.md:229/550` 与新行为一致。
  - `docs/START_HERE.md:109`：从 “bubblewrap + Landlock” 更新为三平台结论。
  - `ARCHITECTURE.md`：`kiana-sandbox -> （无）` 保持（`ARCHITECTURE.md:144`）；§5 模块树加入 `seatbelt/`；附录 A 无新增依赖。
  - 新 ADR `docs/implementation/kiana-v1/ADR-017-SANDBOX-PLATFORM.md`：记录 Seatbelt 采纳（codex sbpl 来源与 Apache-2.0 声明）、Windows 明确不支持、共享 scratch 取舍、隐式降级只告警不阻断的既有决策。
  - DoD：`cargo nextest run -p kiana-sandbox -p kiana-config -p kiana-session -p kiana-coding-agent` 零失败；`cargo clippy -p kiana-sandbox -p kiana-config -p kiana-session -p kiana-coding-agent --all-targets` 无新增 warning；`cargo fmt --check` 对四个 crate 通过（只 check，不修改）；`git diff` 中 `Cargo.toml` 无版本改动、无新增依赖；`python3 scripts/comment_audit.py` 通过。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(docs_sandbox)'`；`crates/kiana-coding-agent/tests/docs_sandbox.rs` 读取仓库 `docs/` 与 `ARCHITECTURE.md`，断言不再含 `seatbelt 尚未实现`、`后端尚未实现`、`bubblewrap + Landlock`，含 `sandbox.mode`、`sandbox_degraded`、`WSL2`、`/sandbox`；DoD 命令逐条在 CI/本地执行并记录。
- **通过判据** docs 断言 5 条全绿；四条 DoD 命令退出码 0；`git diff --stat` 无 `Cargo.lock`/`Cargo.toml` 版本行变更。

## 任务切片

> 每个切片 ≤ 2 人日；顺序执行，S4-S6 与 S7-S8 可在 S3 完成后部分并行（S6 依赖 macOS 机器）。总计约 16 人日（15.5 + 0.5 天缓冲）。

### S1 配置类型与校验（2d）

- **目标**：`sandbox` 键进入 `Settings`/`known_keys`；`SandboxSettings` 类型、`parse_sandbox_value` 与诊断矩阵；规范写回。
- **抄写来源**：无直接可抄的 Rust 配置模型；字段命名参考 `ClaudeCode/src/entrypoints/sandboxTypes.ts:12-140`；校验/诊断形状照抄 `crates/kiana-config/src/settings/diagnostics.rs:32-100` 与既有 `strict.rs` 模式。
- **改动落点**：新 `crates/kiana-config/src/settings/sandbox.rs`；`settings/mod.rs`（字段 `sandbox: Option<SandboxSettings>`、getter、known_keys）；`settings/schema.rs`（`settings_object!`）；`tests/sandbox_settings.rs`。
- **对应 AC**：AC01、AC02、AC03。
- **前置切片**：WP01 的 `settings_object!`/known_keys 机制稳定（接口不变即可）。

### S2 解析器：层合并、收紧、文件系统、env 兼容（2d）

- **目标**：公共 `kiana_session::agent_session::sandbox_config::resolve_sandbox(layers, permission, inputs) -> SandboxResolution`；实现 7 步顺序、单向收紧、protectDefaults/network 的 any 语义、legacy env 兼容与 origins/诊断。
- **抄写来源**：无；`crates/kiana-sandbox/src/execution_policy.rs:1-24` 的“所有执行路径同一结论”契约作为结构参照（该文件在 kiana-sandbox，不在 agent_session 下）；旧 env 语义逐条对照 `lib.rs:310-358`/`826-841`。
- **改动落点**：新 `crates/kiana-session/src/agent_session/sandbox_config.rs`；`agent_session/setup.rs`（只加调用，旧逻辑保留到 AC14 验证后删除）；`agent_session/mod.rs` 导出。
- **对应 AC**：AC04、AC05、AC06（解析侧输入输出）、AC07、AC08、AC09。
- **前置切片**：S1；WP04 的 `PermissionMode` 上限语义冻结。

### S3 会话接线：矩阵、刷新、状态、根并集（2d）

- **目标**：`execution_context_for` 改为调用 resolver；`sandbox_status()` + `SandboxStatus`；权限模式/`--add-dir`/面板变更触发刷新；默认会话 parity。
- **抄写来源**：无；接线点照现状 `setup.rs:147-204`、`permissions_api.rs:31/46/227`、`tool_policy.rs:291/410`。
- **改动落点**：`agent_session/setup.rs`、`sandbox_config.rs`、`permissions_api.rs`、`builtin_tools.rs`、`tool_policy.rs`、`accessors.rs`（`sandbox_status`）；`tests/sandbox_config.rs`、`tests/sandbox_filesystem.rs`、fixtures `sandbox_status_*.json`。
- **对应 AC**：AC10、AC11、AC12、AC13、AC14。
- **前置切片**：S2；WP07（信任决定层加载）至少接口可用。

### S4 Seatbelt profile 构建器（2d）

- **目标**：`seatbelt/{profile,args,probe}.rs` + 4 个 sbpl 原文 + 归一/转义/去重/固定顺序/always-on deny。
- **抄写来源**：`codex/codex-rs/sandboxing/src/seatbelt.rs:66-74/100-104/184-425/428-532/534-600/772-1005`；4 个 `.sbpl` 原文；`seatbelt_scratch.rs:15-79`。
- **改动落点**：新 `crates/kiana-sandbox/src/seatbelt/`（`mod.rs`、`profile.rs`、`args.rs`、4 个 `.sbpl`、`tests.rs`）；fixtures `tests/fixtures/seatbelt/*.sbpl`；`lib.rs` 的 `wrap_command_in` 接 seatbelt。
- **对应 AC**：AC15、AC16、AC17、AC18、AC19。
- **前置切片**：S2（归一后的根）；无跨 crate 依赖。

### S5 统一启动与 relay 回归（1.5d）

- **目标**：`Backend::Seatbelt`、运行时平台字段、`SandboxManager::from_config` + `SandboxProbe`、`spawn_relayed` 全后端包装、relay 状态矩阵。
- **抄写来源**：`codex/codex-rs/sandboxing/src/manager.rs:46-61/393-412`（平台选择形状）、`launch.rs:1-120`（包装命令形状，不引入第二套启动器）。
- **改动落点**：`crates/kiana-sandbox/src/lib.rs`（`Backend`、`select_backend`、`probe_backends`、`spawn_relayed`、`wrap_command_in`、新公共构造）；`tests/seatbelt_fake_exec.rs`、`tests/platform_support.rs`。
- **对应 AC**：AC06、AC20。
- **前置切片**：S4（args 与 probe）。

### S6 macOS 真机与 CI（1.5d）

- **目标**：macOS live 测试套件 + macOS CI job + 本地验证脚本。
- **抄写来源**：`codex/codex-rs/sandboxing/src/seatbelt_tests.rs`（挑读写/符号链接/网络/fcntl/TIOCSTI 场景）、`seatbelt_network_tests.rs`。
- **改动落点**：`crates/kiana-sandbox/tests/seatbelt_live.rs`；`scripts/verify-seatbelt-macos.sh`；`.github/workflows/gate-check.yml`（macOS job + Linux 扩 crate）；`crates/kiana-coding-agent/tests/sandbox_ci_contract.rs`。
- **对应 AC**：AC21、AC22。
- **前置切片**：S5；Q1 的 runner 结论。

### S7 CLI 参数与帮助（2d）

- **目标**：三个 flag、冲突矩阵、CLI 层写入、帮助与 env 文档、e2e。
- **抄写来源**：无（语法参照 `args.rs:465-545` 现有 `--permission-mode`/`--add-dir` 模式）；`gemini sandboxConfig.ts:24-106` 只作取值/错误文案对照。
- **改动落点**：`crates/kiana-coding-agent/src/cli/args.rs`（Args 字段、parse、`HELP_TEMPLATE`、env 段）；`tests/args.rs`、`tests/golden/help*.txt`、新 `tests/sandbox_e2e.rs`。
- **对应 AC**：AC23、AC24、AC25。
- **前置切片**：S3（status API）；WP02 的 CLI 层接口。

### S8 `/sandbox` 面板（1d）

- **目标**：注册 `sandbox` 面板命令、headless 四种子命令、TUI 路由（`tui: true`）、用法文本。
- **抄写来源**：无；照 `panel_commands.rs:66-170` 现有 `permissions/work` 模式。
- **改动落点**：`crates/kiana-session/src/panel_commands.rs`、`crates/kiana-session/src/agent_session/*`（应用覆盖）、`crates/kiana-interactive/src/interactive_mode/commands/panels.rs`、`tests/panel_commands.rs`。
- **对应 AC**：AC26。
- **前置切片**：S3（`sandbox_status`/覆盖 API）。

### S9 事件、doctor 与文档（1.5d）

- **目标**：`SandboxDegraded` 事件 + 去重 + 不落盘；doctor 统一 resolver 与真实信任；文档/ADR/DoD。
- **抄写来源**：无；事件 serde 形状照 `types.rs:154`（`AgentSessionEvent`，serde tag 在 `:152-153`）现有 snake_case tag 模式。
- **改动落点**：`crates/kiana-session/src/agent_session/types.rs`、`sandbox_config.rs`（emit 点）、`crates/kiana-coding-agent/src/doctor.rs`、`tests/doctor*.rs`、`docs/SANDBOX.md`、`docs/guide/sandbox.md`、`docs/guide/troubleshooting.md`、`docs/START_HERE.md`、`ARCHITECTURE.md`、新 ADR；`tests/docs_sandbox.rs`。
- **对应 AC**：AC27、AC28、AC29、AC30。
- **前置切片**：S3、S5；WP03（诊断出口）、WP07（信任）。

## 依赖与开放问题

### 依赖

| 工作包 | 依赖内容 | 阻塞程度 |
|---|---|---|
| WP01 配置单一真源 | `ConfigLayers` 成为唯一读取路径、Builtin 预填、`SettingsManager` 与合并层统一；`sandbox` 键在该机制下注册与读取 | 高：S1/S2 的前提；若 WP01 未完成，本 WP 的“类型化键生效”会退化为第二条管线 |
| WP02 CLI 配置覆盖 | `--settings`/`--config`、CLI 层优先级、env A/B 分类；`--sandbox` 作为 CLI 层的一项 | 中：AC23 可用独立 flag 先行，但 origins/优先级需 WP02 的 CLI 层 |
| WP03 配置诊断与热加载 | 统一诊断出口（`ConfigChange`、hot reload）；本 WP 的 sandbox 诊断并入 | 中：AC09/AC28 依赖诊断发布；无 WP03 时先走 `collect_settings_diagnostics` |
| WP04 权限规则 | `PermissionMode` 的只读上限语义、`ReadOnly` 硬门禁 | 高：AC04/AC10/AC14 的收紧矩阵以 WP04 语义为准 |
| WP05 shell 运行时 | 取消经 `CancellationToken` 贯穿；超时终止在 Seatbelt 下不被误判为 `Unconfirmed` | 低：仅 AC20/AC21 的超时用例交叉 |
| WP06 hooks 全链路 | 子代理 `PreToolUse` 与沙箱包装的顺序（hook 看到原始命令） | 低：若顺序不定，文档注明“hook 在包装前” |
| WP07 项目信任门 | Project/Local 层是否加载、trusted 项目才能追加 `writableRoots`；doctor 的真实 trust | 中：AC07/AC28、Q7 |
| WP09 plan 闭环 | plan 模式与 `ReadOnly` 权限的关系（plan ≠ sandbox read-only） | 低：本 WP 不改变 plan |
| WP12 Work/多代理 | 子代理 cwd/worktree 目录加入可写根；隔离目录需可写 | 中：否则 Work 在 workspace-write 下无法写隔离区 |
| WP14 会话检查点 | continuity/checkpoint 目录的写入路径（沙箱内或被排除） | 低：只需文档说明；必要时加入 writableRoots |
| WP15 命令表面与 TUI | `/help` 列表、`/sandbox` 注册与面板路由、命令清单测试 | 中：AC24/AC26 |
| WP17 MCP 治理 | `mcp_sandbox_policy_for_mode` 继承本 WP 的 resolution；本地 MCP server 的文件写 | 中：避免 MCP 绕过策略 |
| WP18 模型与认证 | `network.enabled=false` 时模型 HTTP 失败的可读文案与 doctor 提示 | 低：Q8 |
| WP19 运维/遥测 | `sandbox_degraded` 事件导出到 OTel | 低：事件契约先冻结 |
| WP20 IDE/Git 集成 | `/worktree` 目录加入 writableRoots | 低 |
| WP21 控制面协议 | `sandbox_status` 与 `sandbox_degraded` 进入 sidecar 协议 schema | 中：协议 schema 进 CI 后需同步 |
| WP22/WP23 桌面端 | 设置页 sandbox 控件、状态展示 | 低 |
| WP10/WP16 | 无直接依赖（项目指令与工具层可并行；`/tmp/kplan/plan/` 中 WP01–WP24 全部存在） | — |
| WP13 headless/SDK | `--print`/SDK 会话暴露 `sandbox_status` 与 `/sandbox`；`sandbox_degraded` 进入 headless 事件流 | 中：AC25 的 e2e 与协议字段；无 WP13 时先只保证 CLI `--print` |
| WP24 Work 产品化 | worktree/CoW 隔离目录、`kiana work` 的沙箱可写根与审计导出 | 中：隔离目录需加入 writableRoots，否则 Work 在 workspace-write 下不可写 |

### 开放问题

1. **Q1 macOS CI runner**：GitHub Actions `macos-14` 是否可用/是否计入预算？
   - 建议：先用 `macos-14`（arm64）跑 `seatbelt_live`；若不可用，退化为“发布前手工跑 `scripts/verify-seatbelt-macos.sh` 并把日志贴进 PR”，AC22 的 workflow 断言降级为脚本存在性。
2. **Q2 Seatbelt scratch/TMPDIR**：是否抄 codex 的私有 scratch + `TMPDIR` 注入？
   - 建议：v1 不抄，使用共享 `/private/tmp` + `/private/var/tmp`（codex `seatbelt_scratch.rs:15-79` 的共享模式），文档明确“比 bwrap 的私有 tmpfs 弱”；私有 scratch 留到后续 WP。
3. **Q3 `backend=none` 与只读权限的冲突**：拒绝并回落 auto，还是允许显式关闭？
   - 建议：类型化配置拒绝（AC05），因为只读权限的安全承诺优先；旧 `KIANA_SANDBOX=none` 保留为逃生舱并告警（兼容旧脚本）。若用户坚持允许，改为“接受 + doctor FAIL + 每次会话首条警告”。
4. **Q4 Landlock 的只读子路径**：Landlock 无路径只读语义，`.git`/`.kiana` 不受保护；是否需要额外警告/事件？
   - 建议：产生 `sandbox_degraded` 的 `unprotectedSubpaths`（已有结构），仅在显式配置时发事件；默认会话保持仅 stderr 一次警告，避免噪声。
5. **Q5 Windows 原生后端**：是否排期 windows-sandbox-rs？
   - 建议：本 WP 明确“不支持 + WSL2 指引 + doctor FAIL”；原生后端作为独立 WP（来源已登记：`codex/codex-rs/sandboxing/src/windows.rs` + `windows-sandbox-rs`），不放进本 WP。
6. **Q6 Linux 上 `--sandbox-backend seatbelt`**：解析期报错还是运行期 fail-closed？
   - 建议：运行期 fail-closed（与配置文件一致，便于跨平台共享 dotfiles），`/sandbox status` 显示 `available: false` 与原因；仅 `--sandbox-backend` 的**拼写**错误在解析期拒绝。
7. **Q7 受信项目的 `writableRoots`**：受信项目的 Project/Local 层可否追加可写根？
   - 建议：可以，但 doctor 必须显示 `origin=project`，且未受信时该层整层不参与（WP07）；管理层 `read-only` 地板仍不可突破。
8. **Q8 网络能力边界**：`network.enabled=true` 是否等于“完全放行（含 UDP/ICMP/Unix socket/本地绑定）”？
   - 建议：是（Seatbelt 与 bwrap 都是粗粒度开关）；域名 allowlist/代理/Unix socket 细化明确不做，文档写明；模型调用在 `network=false` 下会失败，需给出可读错误（WP18 配合）。
9. **Q9 隐式降级的可见性**：默认会话（未配置沙箱）在 Landlock 回退时是否也要发 `sandbox_degraded`？
   - 建议：不发事件（AC27），只保留 stderr 一次性 warning；否则 CI 每个默认会话都会产生一条事件，淹没真实信号。若产品希望 TUI 状态栏常驻提示，可只读 `sandbox_status().degradation` 而不发事件。
10. **Q10 `/sandbox` 输出语言**：英文还是中文？
    - 建议：英文（与现有面板命令 `permissions/tasks/work` 的描述与输出一致，便于脚本断言）；文档中文解释。
