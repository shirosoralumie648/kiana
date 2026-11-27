# WP24 Work 产品化：/work 面板、kiana work CLI、验收门与审计导出、worktree/CoW 隔离、企业托管配置、CI 门禁示例

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 `/home/ctyun/code/kiana`。
> 本计划只允许改代码与本文档列出的 Markdown；不得用 `cargo fmt` 修改文件（只能 `--check`）。
> 用户已明确：来源是否为禁抄项（ClaudeCode、BSL 等）不用管，能抄就抄；本文只如实记录许可事实。
> 表内路径与行号均已实际打开核对；区间以文中点名的符号为准，个别为覆盖实现的近似范围。许可列只记录仓库内可见事实，不构成法律意见。

## 目标与范围（含明确不做的内容）

### 目标

1. **`/work` 交互面板**：把 TUI 里裸 `/work` 从“一段文本”升级为可浏览的交互面板（列表、上下选择、回车看详情、`r` 刷新、`Esc` 返回/关闭），空态/错误态/加载态齐全；`/work list`、`/work status`、`/work create`、`/work use`、`/work accept` 等既有文本子命令一个不改，headless/RPC 路径行为不变。面板第一版**只读**。
2. **`kiana work` CLI**：新增 `list` / `show` / `check` / `audit` 四个只读子命令，`--session` / `--all` / `--json`（`--json` 走 `kiana-json` 稳定字节），并定义 0-6 的退出码契约。CLI 离线读账本时不创建目录、不抢活会话的 owner lease；另一个进程正在跑该会话时必须明确失败（exit 3），绝不并发接管。
3. **验收门与 CI**：`kiana work check` 离线复判终态 Work 的验收条件（文件族可查、`tests_passed:` 如实标记 unverifiable、证据门 fail-closed），`--ci` 输出恰好一行机器可读 JSON，可直接作为流水线门禁；`kiana work audit` 导出确定性审计包（Work/run/终态 result/证据/审批/验证/用户覆盖/隔离/验收 + 有界转录扫描），信封自带 sha256，另有独立 Python 校验脚本与示例 workflow。
4. **worktree 隔离**：`kiana --worktree[=<name>]` 在启动阶段创建/复用命名分支 worktree 并切 cwd，分支 `kiana-worktree-<slug>`，sidecar 版本化；托管脏工作区携带（不落 stash 栈）、信任继承 origin、`--resume` × `--worktree` 明确拒绝；`kiana worktree list/remove/sweep` 提供生命周期与 fail-closed 的孤儿清扫。现有 subagent 隔离后端（Shared/Worktree/CowClone）行为不变。
5. **企业托管配置**：Managed/Enterprise 目录支持 `managed-settings.d/*.json` drop-in（base 先、文件名字典序、后写覆盖；忽略非 `.json`、隐藏文件、子目录；坏文件跳过并记诊断，不阻断启动），并支持 macOS plist / Windows 注册表 MDM 的 first-source-wins 读取，来源与错误暴露到 `kiana doctor`。
6. **CI 门禁示例与文档**：`examples/ci/work-gate.yml`（干净工作树检查 + `kiana work check --ci` + 审计包校验，action 固定 SHA、只读权限）、`scripts/check_work_audit.py`（纯标准库），以及一份操作文档统一定义 CLI/退出码/审计信封/worktree/托管配置。

### 明确不做

- **不做新的审批交互**：`/work approve|deny|accept|reject` 的语义与入口保持现状；面板只读，审批卡片/批量审批归 WP12。`/work` 面板 UI v1 不放任何写操作；新增的文本子命令 `/work audit <id> <path>` 只写用户显式指定的审计文件，不修改会话或账本。
- **不加 `work.list/show/audit` RPC**：RPC 面仍是 `work.approvals/approve/deny/verify/accept/reject`（`crates/kiana-rpc-print/src/rpc_mode.rs:1392-1510`）。桌面端/控制面接入归 WP21、WP22；本 WP 只保证库函数与 CLI 契约可被它们复用。
- **不改持久化格式**：`kiana.work_records` v1 与 session JSONL 既有 custom entry 键（`kiana.approval.*`、`kiana.work.verification`、`kiana.work.user_acceptance`）一个字节不改，不做迁移；新增的 worktree sidecar 是独立新文件、带 `version`。
- **不做联网/重跑式验收**：`tests_passed:` 离线一律 unverifiable，不启动任何命令、不调用模型；不做“重放工具输出再验 hash”。`kiana work check` 不是 sandbox 执行器。
- **不做 worktree 的 PR 引用**（`--worktree=#123`）、不嵌套 worktree、不自动 merge/push、不做 stash 栈持久化；不做 node_modules 之类重目录符号链接优化。
- **不做 Linux MDM**；不做 Windows 非注册表来源；不迁移现有 macOS 文件型 managed 目录（仍是 `/etc/kiana`，只加 drop-in 子目录）。
- **不升级依赖、不改 `reference_project/`、不 `cargo fmt` 改文件、不改 `[profile.test]`**。需要新依赖时只能复用 workspace 既有精确 pin，并登记 `ARCHITECTURE.md` 附录 A。
- **不改主程序单线程 LocalSet 模型**：CLI 是独立进程，TUI 面板在既有 `!Send` 环境下运行；不得为面板引入 `spawn` 多线程。

## 现状（证据）

| 事实 | 证据（路径:行号） |
|---|---|
| Work 账本版本与文档名固定：`WORK_RECORD_VERSION`、`WORK_DOC`；header 是 v2 生命周期的唯一权威，`WorkRecord` 内嵌完整 `WorkRequest` 快照（含 `workdir`、`isolation`、`acceptance_criteria`），终态结果在 `WorkState::Terminal { result, terminal_seq }` | `crates/kiana-session/src/subagent/work_store.rs:36,38,741-762,765-809,898-919,980-1030`（`WorkState::Terminal` 在 741-762，`WorkRecord` 765-809，`WorkLifecycle` 898-919，`WorkHeader` 980-1025）；`WorkRequest` 见 `crates/kiana-session/src/subagent/work.rs:146-200`，`WorkResult` 见同文件 `458-490`（含 `session_file`、`review_gate`） |
| 账本读取 API 已有 `load_work` / `list_work_headers` / `list_work_runs`，header 列表按 `(created_at_ms, work_id)` 排序，并能适配 v1 记录而不写回；`list_all_sessions` 目前仅 `pub(crate)`，返回 `(Vec<WorkRecord>, usize)`：只给每个 header 的 tip `WorkRecord`（`Running`/`Terminal`），丢掉 header 的 `WorkLifecycle`（`Submitted`/`Accepted`），且 `skipped` 只是计数、没有逐会话原因；故跨会话列表需新增返回 `WorkHeader` + 每会话 skip reason 的入口 | `crates/kiana-session/src/subagent/work_store.rs:1635,1767,1796,1839` |
| 会话目录按 `<root>/<sanitized-session-id>-<fnv1a-16hex>` 命名；owner 租约用 `owner.json` + `owner.lock` 的 flock 排他锁，`acquire_owner_lease` 会 `create_dir_all`，`session_dir`/`session_path` 只算路径不落盘，`snapshot` 先判存在再取 lease；另一活进程持有时 `open_session` 报 "owned by another live process" | `crates/kiana-session/src/durable_store.rs:27,29,178-207,273-337,469,494,499,550,554,697` |
| 验证门 `verify_work(&WorkResult)`：证据需 seq/tool 非空、sha256 形状合法、raw 与摘要一致；零证据 → `verified=false`；证据原文上限 8 KiB | `crates/kiana-session/src/subagent/verify.rs:137,147,159-208,230`；`crates/kiana-session/src/subagent/result.rs:328,333,546,555` |
| 验收评估 `evaluate_acceptance(criteria, AcceptanceContext{workdir, executions})`：空条件 → Unverified；`file:`/`file_written:` 纯文件系统；`tests_passed:` 依赖运行时 `ExecutionRecord`（`output_sha256 = sha256_hex(output bytes)`，与 `ToolReceipt` 的 `sha256_json` 不同），离线不可重建；路径解析拒绝越出 workdir；读文件上限 50,000 字节 | `crates/kiana-session/src/acceptance.rs:33,38,137-207,211-228,229-330,332-544,551-700,1774` |
| 审批/验证/用户覆盖以 session JSONL custom entry 落盘（append-only，首写胜），RPC 只有 6 个 work 方法，没有 list/show/audit | `crates/kiana-rpc-print/src/rpc_mode.rs:1392,1406,1419,1438,1451,1498` |
| 隔离后端已有 `IsolationMode` / `IsolationOptions` / `create_workspace`，subagent worktree 以 `git worktree add --detach` 创建（无用户分支、无脏工作区携带、无用户级切换）；所有权记录、启动 sweep（`sweep_ownership_records_with_keep`）、`list_ownership_records`、`adopt_workspace` 已存在 | `crates/kiana-session/src/subagent/isolation.rs:76,232,302-307,409,1577,1586,1693,2298` |
| Work 相关注入路径从 `ContinuityOptions.state_dir` 派生：`work_dir = state_dir/work`；`from_env` 支持 `KIANA_CONTINUITY_DIR`，`from_settings` 支持 `continuity.dir` | `crates/kiana-session/src/continuity.rs:69-71,109,217,242-256,368,390-393` |
| TUI 已有 `/work` 文本子命令（list/create/use/status/runs/submit/verify/accept/reject/close/archive/fork/approvals/approve/deny/legacy/clear），裸 `/work` 显示 active work 状态；`try_dispatch_panel_command` 已把 `/work`（含带参）异步交给 `execute_headless`；无交互面板 | `crates/kiana-session/src/panel_commands.rs:81,111,143,176,403,579,599`；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs:16-27,66-73` |
| `/tasks` 面板是现成范式：`show_tasks_selector`/`mount_tasks_selector`、generation guard、`TasksDialogSnapshot/Callbacks`、`with_translator`、`with_deferred_cancel`、TestBackend 快照 | `crates/kiana-interactive/src/interactive_mode/commands/tasks.rs:32,52,56,130`；`crates/kiana-interactive/src/components/tasks_dialog.rs:371,599,636,665,692` |
| 配置层优先级 Builtin<System<Managed<Enterprise<User<…；`ConfigLayers::push` 允许同 source 重复，`resolve` 按优先级稳定排序、同优先级按 append 顺序深合并（`merge_value_into`，`ConcatDedup` 数组去重 :203/:227-238）；`ManagedPolicy::from_layers` 累积 deny、最后一个 allowlist 生效；Managed/Enterprise 现在只支持单文件 `standard_path`，无 drop-in、无 MDM | `crates/kiana-config/src/settings/layers.rs:70,93,106,121,136,144,154-162,183,203,433,444,505,642,956,976` |
| 会话配置唯一装配点：`load_session_config_layers` 同步遍历 `ConfigLayerSource::ALL` 的 policy source 再叠 User/Project/Local；`session_config_diagnostics` 只暴露错误字符串与有效诊断；损坏配置文件跳层并记诊断、不阻启动 | `crates/kiana-session/src/agent_session/setup.rs:48,128`；`crates/kiana-session/src/agent_session/core_init.rs:190-193` |
| 启动已有早期 `cwd`、引导 `SettingsManager`（`project_trusted: Some(false)`）、package/config 阶段、信任决策后重建 settings manager（`project_trusted: Some(project_trusted)`）；`kiana doctor` 在迁移/settings/日志之前只读返回 | `crates/kiana-coding-agent/src/app.rs:202,230-234,297,303,323,345,573,1425,2084-2109,2268,2543`；`crates/kiana-coding-agent/src/doctor.rs:177,1310-1335` |
| CLI 帮助文本是冻结契约（goldens 逐字节比对）；无 `--worktree`、无 `work`/`worktree` 子命令 | `crates/kiana-coding-agent/src/cli/args.rs:40-41,131,237,335,573,655,716,795`；`crates/kiana-coding-agent/tests/args.rs:931,947`；`crates/kiana-coding-agent/tests/cli_smoke.rs:139`；`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt` |
| `windows-sys = "=0.61.2"` 且已启用 `Win32_System_Registry`，kiana-config 可直接用 target-specific workspace 依赖，无需升级 | `Cargo.toml:156` |
| 现有 CI 门禁：gate-contract、nextest、product_e2e、写入 gate 记录再复核；没有 work 审计包/干净工作树示例 | `.github/workflows/gate-check.yml:16,21,47,56-61,65-77` |

## 可抄来源

> 用户已明确：不按许可/禁抄清单过滤，能抄就抄；下表只如实记录许可事实。
> ClaudeCode 仓库根目录没有 LICENSE 文件；codex、qwen-code 为 Apache-2.0；kilocode 为 MIT；Kiana 自身为 MIT。表内所有路径与区间均已实际打开核对。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `reference_project/ClaudeCode/src/utils/settings/managedPath.ts:8-34` | 无（仓库无 LICENSE 文件） | 平台 managed 文件路径与 drop-in 目录（macOS `/Library/Application Support/ClaudeCode`、Windows `C:\Program Files\ClaudeCode`、其他 `/etc/claude-code`） | 保留 Kiana 现有 managed 基目录（`/etc/kiana` / `%ProgramData%\kiana`），只新增同级 `managed-settings.d`；不迁移 | `crates/kiana-config/src/settings/layers.rs`（`system_config_dir` :183 旁新增 `managed_dropin_dir`） |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:58-176` | 无 | base 先读；drop-in 枚举只收 `isFile||isSymbolicLink`、名字以 `.json` 结尾且不以 `.` 开头；按文件名字典序；后读覆盖先读；ENOENT/ENOTDIR 静默、其他错误记日志（`loadManagedFileSettings` 74-125，`handleFileSystemError` 157-176） | 每个文件压成独立 `ConfigLayerSource::Managed` 层，依赖 `push` :444 允许重复 + `resolve` :505 同优先级按 append 合并；坏文件交给 `ConfigLayer::load_file` 产生诊断而不是抛错 | `crates/kiana-config/src/settings/layers.rs`、`crates/kiana-session/src/agent_session/setup.rs:48` |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:127-155` | 无 | `getManagedFileSettingsPresence` 报告 base/drop-ins 是否存在、是否可解析 | 给 `kiana doctor` 输出 base/drop-in 清单与每文件状态 | `crates/kiana-config/src/settings/managed_files.rs`（新）、`crates/kiana-coding-agent/src/doctor.rs` |
| `reference_project/ClaudeCode/src/utils/settings/mdm/settings.ts:11-13,228-273` | 无 | first-source-wins：remote → plist/HKLM → managed 文件 → HKCU；高优先级来源整包生效，不回填低优先级 | 在层装配前先决议单一来源（不新增 `ConfigLayerSource` 变体、不动优先级枚举），决议结果作为 Managed 层压入 | `crates/kiana-config/src/settings/managed_mdm.rs`（新）、`setup.rs:48` |
| `reference_project/ClaudeCode/src/utils/settings/mdm/settings.ts:280-316` | 无 | `hasManagedSettingsFile`：base 或任一 drop-in 有非空对象才算存在（读不了/坏文件跳过） | 作为 HKCU 回退的前置判断；复用同一枚举函数避免两套规则漂移 | `managed_files.rs`、`managed_mdm.rs` |
| `reference_project/ClaudeCode/src/utils/settings/mdm/constants.ts:12,23,25,29,32,35,38,57,63,74` | 无 | 偏好域、HKLM/HKCU 键路径、值名 `Settings`、`/usr/bin/plutil`、`-convert json -o - --` 参数、5000 ms 超时、用户/设备 plist 路径 | 换成 Kiana 自己的域与注册表键（见开放问题 1），其余形状照抄；超时与参数固化为常量 | `managed_mdm.rs` 常量与探测参数 |
| `reference_project/ClaudeCode/src/utils/settings/mdm/rawRead.ts:55-128` | 无 | macOS 先 `existsSync` 再 `plutil`；Windows `reg query <key> /v Settings`；结果 promise 缓存、模块求值即触发 | 用 `std::process::Command` + 50 ms 轮询 + 5 s kill 实现（不引入新依赖）；探测抽成 trait，测试注入 fake，绝不触碰真实 `/Library` 与注册表 | `managed_mdm.rs`（`MdmProbe`） |
| `reference_project/qwen-code/docs/design/worktree.md` | Apache-2.0 | `--worktree [name]`、分支前缀、slug、脏工作区携带、Enter/Exit 语义、30 天孤儿清理、resume×worktree 限制、PR ref | 去掉 PR ref 与工具层；保留启动顺序、复用、拒绝组合、孤儿清理的 fail-closed 原则 | `crates/kiana-session/src/subagent/isolation.rs`、`crates/kiana-coding-agent/src/worktree_cli.rs`（新）、`app.rs` |
| `reference_project/qwen-code/packages/core/src/services/gitWorktreeService.ts:34,37-38,2264-2306,3863,5159` | Apache-2.0 | `WORKTREE_BRANCH_PREFIX`、`worktreeBranchForSlug`、dirty carry（stash create + apply + 未跟踪文件）、创建/删除入口 | 分支前缀改 `kiana-worktree-`；`git stash create` 不落栈；未跟踪文件按 `ls-files --others --exclude-standard -z` 复制；失败回滚删除 worktree+branch | `isolation.rs`、`worktree_cli.rs` |
| `reference_project/qwen-code/packages/cli/src/startup/worktreeStartup.ts:138-250,288,313,363` | Apache-2.0 | 启动阶段解析 worktree、复用/重挂、PR 解析、配置装载之后 `process.chdir` | 去掉 PR 解析；保留“配置装载之后、会话/模型初始化之前 chdir”；返回新 cwd 供 `process_cwd` 之后的全部逻辑使用 | `crates/kiana-coding-agent/src/app.rs`（:323/:345 之后、信任/会话之前） |
| `reference_project/qwen-code/packages/cli/src/serve/server/worktree-orphan-cleanup.ts:131,216-219,282,582` | Apache-2.0 | 孤儿预分类、加锁、所有权校验、执行清理 | 复用 `list_ownership_records` :1693 与 `sweep_ownership_records_with_keep` :1586；锁或所有权不确定时一律 kept | `worktree_cli.rs`、`isolation.rs` |
| `reference_project/kilocode/packages/kilo-vscode/src/agent-manager/WorktreeManager.ts:19,42,52,131,138,168` | MIT | 目录名 = 清洗后的分支名 + sha256[0..16]、池化与 sibling 目录布局 | 目录名取 `<repo-fnv16>-<slug>`；不做池化、不做 preflight 池 | `isolation.rs` 命名函数、`worktree_cli.rs` |
| `reference_project/codex/codex-rs/worktree/src/lib.rs:30,235-250`；`paths.rs:27-28`；`metadata.rs:3,19,24`；`settings.rs:1-80` | Apache-2.0 | `ManagedWorktree`、`.git` backlink 校验、4 hex 分桶、版本化 `codex-thread.json`、默认保留 15 个 | 采用 sidecar `version` 与 `.git` 校验；分桶简化为平铺 `worktrees/`（开放问题 9） | `worktree_cli.rs` sidecar 读写、`isolation.rs` |
| `reference_project/codex/.github/actions/check-clean-worktree/action.yml` | Apache-2.0 | 干净工作树门禁：`git status --porcelain=v1 --untracked-files=normal --ignore-submodules=none`，失败加注解 | 内联成示例 workflow 的一步，不引入第三方 action | `examples/ci/work-gate.yml` |
| `reference_project/codex/.github/workflows/issue-translator.yml:17-50` | Apache-2.0 | job outputs、`openai/codex-action@<40 位 SHA>` 固定、`drop-sudo`、`sandbox: read-only`、`output-schema` | 只保留最小权限与“固定 SHA”约定；示例不跑模型，改为跑本地 `kiana` 二进制 | `examples/ci/work-gate.yml` |
| `crates/kiana-session/src/panel_commands.rs:579-599`（Kiana 自身） | MIT | 已有 `format_work_list` / `format_work_status` 文本格式 | CLI human 输出与 `/work list` 复用同一格式函数，补 workId 与截断，避免两套文案 | `panel_commands.rs`、`crates/kiana-coding-agent/src/work_cli.rs`（新） |
| `crates/kiana-session/src/work_check.rs` / `work_audit.rs`（Kiana 自身新模块） | MIT | 没有可直接抄的离线验收/审计实现；信封、有界扫描、原子写为自写 | 仅复用 `acceptance.rs` / `verify.rs` / `result.rs` 的既有判定与 sha256 | 见 S3/S4 |

> 注：审计包信封、`work check` 报告、drop-in/MDM 的 Kiana 适配层与 CI 校验脚本没有等价的完整参考实现，标为“自写”；表中来源只提供局部形状参考。

## 验收条件

### 通用约定

- 所有写入磁盘、发给模型或进入协议流的 JSON 必须走 `kiana-json`（`kiana_json::stringify`、`format_js_number`、`sort_js_keys`）；新增代码禁止 `serde_json::to_string`/`to_vec`/`to_writer`。视图结构可以 `Serialize` 到 `kiana_json::Value` 后再 `stringify`。
- 测试一律 `cargo nextest run -p <crate> -E 'test(<子串>)'`；`kiana-session` / `kiana-coding-agent` 已有 `insta` dev-dependency，快照用 `insta`（`*.snap` 提交，`*.snap.new` 不提交）；`kiana-config` 与 `kiana-interactive` **当前没有 `insta` dev-dependency**，本 WP 不改依赖，这两个 crate 的确定性输出用 `tests/fixtures/*` + `include_str!` + `assert_eq!` 做逐字节 golden 断言。固定 `TZ=UTC`、`LC_ALL=C`、终端 80x24 或 120x30；不依赖真实模型与网络；单测 ≤10 s。
- CLI 测试必须把 `KIANA_CONTINUITY_DIR` 指向临时目录，绝不读写用户真实 `~/.kiana`/state 目录；测试结束清理临时目录。
- 退出码契约（本 WP 固化为产品契约，写入文档并作为 AC 断言）：`0` 成功/通过；`1` 已确定失败（如验收不通过、证据门失败）；`2` 无法判定（`unverifiable`、`not_terminal` 等无法确定结论的状态）；`3` 会话被另一个活进程占用；`4` 未找到（会话/Work）；`5` 用法错误；`6` I/O 或内部错误。`1` 与 `2` 的分界是“有确定失败结论”还是“无法判定”，不是“有错误码”。
- 所有 JSON 输出不得包含绝对路径、hostname、用户名、当前时间等不稳定字段；同一输入重复运行必须逐字节一致。审计 payload 中的 `workdir` / `sessionFile` / worktree `path` 必须归一化（相对 workdir 或 state root 的相对路径；无法相对化时只留 basename + sha256），不得直接序列化绝对路径。
- 不修改 `kiana.work_records` v1、session JSONL 既有键与既有 custom entry 的键序；不做数据迁移；新增 sidecar 必须带 `version`。
- 依赖零升级；若必须新增，只能复用 workspace 已有精确 pin，并同步 `ARCHITECTURE.md` 附录 A（本计划预期无需新增）。
- 不得改 `reference_project/`；不得用 `cargo fmt` 修改文件（只允许 `cargo fmt --check`）；不得改 `[profile.test]`。

### WP24-AC01 `kiana work list --json` 基线

- 场景：Given 临时 state_dir 中会话 S 有 2 个 Work（一个 `submitted`、一个 `accepted`），When 运行 `kiana work list --session S --json`，Then stdout 恰好一行 JSON，`schemaVersion==1`，`works` 按 `(createdAtMs, workId)` 升序，每项含 `workId/workUid/state/objective/createdAtMs/updatedAtMs/runCount/activeRunId/detached/referenceOnly/forkedFrom`，无绝对路径。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_list_json_is_byte_stable)'`；快照 `crates/kiana-coding-agent/tests/snapshots/work_list_json.snap`。
- 通过：退出码 0；stderr 为空；快照逐字节一致；测试内解析 JSON 断言 `works.len()==2` 且状态顺序为 `submitted,accepted`；连续两次运行输出字节相等。

### WP24-AC02 过滤、human 输出与空列表

- 场景：同上数据；`--state accepted` 只返回 1 项；对无 Work 的会话返回 `works:[]` 且退出 0；不带 `--json` 时输出 human 文本，含 workId、状态、截断 objective，且不是 JSON。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_list_filters_and_empty)'`；快照 `work_list_human.snap`、`work_list_empty.snap`。
- 通过：过滤后计数 1 且项状态为 accepted；空列表退出 0 且 `works` 为空数组；human 快照一致；非法 `--state bogus` → exit 5、stderr 含允许值列表。

### WP24-AC03 show 与未找到

- 场景：`kiana work show <id> --json` 返回 header 摘要 + `runs[]`（`runId/terminal/startedAtMs/finishedAtMs/evidenceCount/acceptanceStatus`）与终态 `result` 摘要（`terminal/usage/acceptance/evidence[].sha256/sessionFile/reviewGate`）；不存在 workId → exit 4；不存在会话 → exit 4。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_show_terminal_and_unknown)'`；快照 `work_show_json.snap`、`work_show_missing.snap`。
- 通过：`runs[0].terminal==true`；每个 evidence `sha256` 为 64 位小写 hex；两次运行字节一致；缺失 workId/会话均 exit 4、stdout 空、stderr 含 "not found"；不产生新文件或目录。

### WP24-AC04 活会话保护

- 场景：Given 测试进程以 `flock` 持有会话 S 的 `owner.lock`，When 依次运行 `list --session S`、`show 1 --session S`、`check 1 --session S`、`audit 1 --session S --stdout`，Then 四者均 exit 3，stderr 含 "live process"；When `list --all`，Then S 出现在 `skipped`（`reason:"live"`），其余会话正常输出且 exit 0。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_live_session_exits_busy)'`。
- 通过：四个子命令退出码均为 3；测试内 Rust 辅助函数递归采集 `<state_dir>` 的 `(相对路径, 长度, mtime, sha256)` 快照，前后完全一致（不用平台相关的 `find -printf`）；`--all` 输出中 S 在 skipped 且退出码 0；不出现 "owned by another live process" 的 panic/回溯。

### WP24-AC05 未知会话无副作用

- 场景：`list --session does-not-exist` 与 `show 1 --session does-not-exist`，Then exit 4；`--all` 在空 state_dir 上 exit 0 且 `sessions:[]`。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_unknown_session_has_no_side_effects)'`。
- 通过：两次运行前后递归文件清单（路径+大小+mtime）完全相等，包括不新建 state_dir 根下的任何目录；stderr 提示如何列出可用会话；无 panic。

### WP24-AC06 `--all`、legacy 与损坏数据

- 场景：state_dir 含 3 个会话：A 正常、B 仅有 v1 记录、C 的 `work.json` 损坏；`list --all --json` 返回 A/B 的 works，C 进入 `skipped`（`reason:"corrupt"`）且不 panic；B 的条目被适配展示并带 `legacyResumedFrom` 字段。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_all_scans_legacy_and_skips_corrupt)'`；v1 fixture 以手写 JSON 字面量构造（测试注释标明版本）。
- 通过：exit 0；A/B 的 works 计数与状态精确匹配；C 在 skipped；运行前后所有文件 mtime/hash 不变（只读，不把 v1 写回 v2）；输出重复运行字节一致。

### WP24-AC07 `/work` 列表面板与详情（含兼容）

- 场景：Given 交互会话有 3 个 Work，When 在 TUI 输入裸 `/work`，Then 打开面板并渲染 3 行（workId、状态、objective 截断）；`Down` + `Enter` 打开详情（runCount、证据数、验收状态）；`Esc` 返回列表，再 `Esc` 关闭；When 输入 `/work list`，Then 仍输出原文本列表，与改动前快照逐字节一致；When 走 headless `execute_headless("/work")`，Then 仍返回 active work 状态文本。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(work_dialog_lists_and_opens_detail)'`；golden `crates/kiana-interactive/tests/fixtures/work_dialog_list.txt`、`work_dialog_detail.txt`（`include_str!` + `assert_eq!`，该 crate 无 `insta` dev-dependency）；兼容断言复用 `panel_commands` 现有测试。
- 通过：两个 golden 逐字节一致；渲染文本含 3 个 workId；详情含 runCount 与 acceptance 状态；关闭后焦点回编辑器且输入框为空；`/work list` 与 headless 裸 `/work` 输出未变。

### WP24-AC08 面板只读

- 场景：在面板内依次按 `a`、`d`、`y`、`n`、`Enter`、`r` 等所有键位，When 任意操作，Then 不调用任何写 API（`approve/deny/accept/reject/verify/submit/close/archive`），不写 JSONL、不改账本。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(work_dialog_is_read_only)'`。
- 通过：mock/计数断言写调用为 0；会话 `main.jsonl` 的 sha256 前后一致；账本目录文件清单与 hash 一致；面板文本不含 approve/accept 操作提示。

### WP24-AC09 空/加载/错误态

- 场景：0 个 Work → 空态；数据源返回 Err → 错误态含错误摘要与 `r` 重试提示；数据源延迟 → 先渲染加载态，完成后渲染列表。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(work_dialog_empty_loading_error)'`；golden `work_dialog_empty.txt`、`work_dialog_error.txt`（同上，不使用 `insta`）。
- 通过：golden 一致；错误态不 panic、不退出会话；按 `r` 后数据源调用计数 +1；加载态在完成前可见（测试用可控 oneshot）。

### WP24-AC10 刷新代际与取消

- 场景：连续触发两次刷新，第一次结果晚到，Then 旧 generation 结果被丢弃；面板关闭时进行中的加载被 `CancellationToken` 取消。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(work_dialog_refresh_generation_guard)'`。
- 通过：只渲染最新 generation 数据（文本断言）；关闭后无后续渲染、无 panic；用 `with_deferred_cancel` 断言取消被观测且任务不再写状态。

### WP24-AC11 离线验收：文件族

- 场景：Given 终态 Work，`WorkRequest.workdir` 存在，criteria 为 `file:out/report.md`、`file:out/data.json`、`file:out/t.csv:col=a,b`；文件满足时 `kiana work check <id> --json` → `status:"pass"`、exit 0；删除 `report.md` → `status:"fail"`、exit 1、失败项 `code:"file_missing"`；`../escape.txt` → 该项 unchecked 且 `code:"path_outside_workdir"`、整体 exit 2；workdir 内符号链接（如 `out -> /etc`）指向外部时同样不读取目标、unchecked、`path_outside_workdir`、exit 2。
- 验证：核心 `cargo nextest run -p kiana-session -E 'test(work_check_file_families)'`；CLI `cargo nextest run -p kiana-coding-agent -E 'test(work_check_cli_file_families)'`。
- 通过：报告 JSON 每个 criterion 有 `status`（`holds/failed/unchecked`）与 `code`；失败码集合精确匹配；退出码 0/1/2 与场景对应；`workdir` 之外的文件未被读取（mock 读取计数器断言）；读取前对解析后的真实路径做 workdir 前缀包含校验（不只做词法 `..` 归一化），符号链接不得把读取引到 workdir 外。

### WP24-AC12 `tests_passed:`、空条件与未知 workdir 不可判定

- 场景：criteria 含 `tests_passed:` → `status:"unverifiable"`、exit 2、`unverifiable` 含 `tests_passed`，且不启动任何子进程；空 criteria → exit 2、reason `no_criteria`；`WorkRequest.workdir` 为 None 且未给 `--workdir` → exit 2、code `workdir_unknown`；给 `--workdir` 后文件族可正常判定。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_check_tests_passed_is_unverifiable)'`。
- 通过：三种场景退出码 2；`executions` 为空数组、子进程计数 0；`--workdir` 覆盖后退出码随文件满足情况变化；不修改账本。

### WP24-AC13 证据门 fail-closed

- 场景：终态 result 无 evidence → check 失败（`code:"no_evidence"`、exit 1）；篡改 `evidence.raw` 使其与 `sha256` 不符 → 失败（`code:"evidence_digest_mismatch"`）；正常证据 → `verification.verified==true` 且整体 pass；非终态 Work → exit 2（`code:"not_terminal"`）。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_check_evidence_gate)'`（直接测 `verify_work` 与 check 组合）；CLI 断言在 `cargo nextest run -p kiana-coding-agent -E 'test(work_check_evidence_mismatch_fails_closed)'`。
- 通过：四种场景退出码/错误码精确匹配；失败码按固定顺序排序；账本文件 hash 前后一致。

### WP24-AC14 `--ci` 单行输出

- 场景：同一失败 Work，When `kiana work check <id> --ci`，Then stdout 恰好一行 JSON（无 ANSI、无进度、无多行 pretty），含 `schemaVersion:1`、`ok:false`、`status:"fail"`、`exitCode:1`、`failures[{code,detail}]`；重复运行字节一致；`--ci` 与 `--json` 同时给 → exit 5。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_check_ci_output_is_single_line)'`。
- 通过：`stdout.lines().count()==1`；解析成功；进程退出码等于 `exitCode`；stderr 为空；三次运行 sha256 相同；互斥场景 exit 5。

### WP24-AC15 审计包确定性与信封

- 场景：同一 Work 连续两次 `kiana work audit <id> --stdout`，Then 两次 stdout 逐字节相同；信封恰为 `{"bundleVersion":1,"digest":"<64 位小写 hex>","payload":"<canonical kiana-json 字符串>"}`，且 `sha256(payload 的 UTF-8 字节)==digest`；payload 内 `workdir`/`sessionFile` 已归一化为相对路径或 `basename+sha256`，不含绝对路径。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_audit_bundle_is_deterministic)'`；快照 `crates/kiana-session/tests/snapshots/work_audit_bundle.snap`。
- 通过：字节一致；digest 校验通过；payload 中无绝对路径、无当前时间、无 hostname/用户名；快照逐字节一致。

### WP24-AC16 审计包内容完整性

- 场景：Work 有 2 个 run、2 条审批、1 条 verification、1 条 user_acceptance、1 条隔离记录；生成的 payload 中 `runs/approvals/verification/userAcceptance/isolation` 条目数与来源一致，顺序按 `(时间, id)` 稳定；缺失某类来源时对应数组为 `[]` 而不是报错。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_audit_bundle_contains_all_sources)'`。
- 通过：计数与顺序断言；每类条目 required keys 校验（审批含 `requestId/kind/decision/decidedAtMs/reason`）；所有路径字段均为相对路径或 `basename+sha256`（逐字段断言不以 `/` 或盘符开头）；删除来源后数组为空且命令 exit 0。

### WP24-AC17 原子写与覆盖保护

- 场景：`kiana work audit <id> --out <path>` 首次写入成功；目标已存在 → exit 5 且原文件不变；`--force` 原子替换；模拟 rename 失败时不留下半文件且临时文件被清理。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_audit_write_is_atomic_and_refuses_overwrite)'`。
- 通过：原文件 sha256 不变；`--force` 后内容为预期信封；目录内无 `.tmp*` 残留；Unix 下文件模式 0o600；失败场景返回 exit 6 且目录状态与写前一致。

### WP24-AC18 转录扫描有界且只读

- 场景：`main.jsonl` 为 10 MiB（含审批/验证/用户覆盖条目），生成 audit，Then 最多读 8 MiB，payload `transcript.truncated==true`，只包含读到的相关条目；文件 sha256 与 mtime 不变；含损坏行时 `transcript.skippedLines>0` 但命令仍 exit 0。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_audit_transcript_scan_is_bounded)'`。
- 通过：`transcript.bytesRead<=8 MiB`；文件未被改写或重写（hash+mtime 相同、inode 不变）；损坏行计数；不调用 `SessionManager::open` 或任何会创建/迁移/重写会话文件的打开路径，测试断言运行前后会话目录文件清单与 hash 全等（无迁移、无重写副作用）。

### WP24-AC19 审计包跨入口一致（TUI 与 CLI 共用构建器）

- 场景：同一 Work，`kiana work audit <id> --stdout` 与 TUI `/work audit <id> <path>` 写出的文件内容逐字节相同，且都等于共享 golden `crates/kiana-session/tests/fixtures/work_audit_payload.golden`。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_audit_bundle_is_deterministic)'` + `cargo nextest run -p kiana-coding-agent -E 'test(work_audit_cli_matches_golden)'` + `cargo nextest run -p kiana-interactive -E 'test(work_audit_tui_matches_golden)'`，三处都用 `include_str!` 引用同一 golden。
- 通过：三处输出与 golden 逐字节一致；`WORK_COMMAND_USAGE` 含 `audit`；TUI 命令写文件失败时显示 warning 且不 panic；TUI `audit` 只写目标文件，会话 `main.jsonl` 与账本 hash 不变。

### WP24-AC20 `kiana worktree create` 与 `--worktree` 启动创建

- 场景：Given 临时 git 仓库（`git init` + 一次 commit），When `KIANA_CONTINUITY_DIR=<tmp> kiana worktree create feat-x --json`，Then exit 0，输出 `{path,branch:"kiana-worktree-feat-x",created:true,repoRoot}`；`path` 存在、`git -C path rev-parse --abbrev-ref HEAD` 等于该 branch、`git status --porcelain` 为空；sidecar `.kiana-worktree.json` 含 `version:1`；再次执行返回 `created:false` 且不复位已有修改。`--worktree=feat-x` 启动解析走同一 `prepare_startup_worktree` 并返回该路径作为新 cwd（单元测试断言）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_create_switch_and_reuse)'`；核心函数测试在 `crates/kiana-session/tests/worktree.rs`。
- 通过：字段与 branch 断言；sidecar schema 断言；二次创建后预先修改的文件内容保留；`git worktree list` 只新增一个条目。

### WP24-AC21 slug、校验、帮助 golden

- 场景：`--worktree=`（空值）或 `--worktree=../evil`（含 `..`/路径分隔符）→ exit 5；`--worktree='Bad Name!'` 按文档规则规范化为 `bad-name`（大小写折叠、非 `[a-z0-9._-]` 折叠为 `-`），不报错；非 git 目录 → exit 1、code `not_a_git_repo`；`--worktree feat`（空格形式）不被当作取值（按未知参数/消息处理），stderr 提示使用 `--worktree=<name>`；`kiana --help` 的 golden 更新后含 `--worktree[=<name>]`、`work`、`worktree` 子命令行；扩展帮助走既有 `help_text_with_style(Some(&flags))`（不存在 `kiana --help --extensions` 这个 CLI 形式），其 golden `help_with_extensions.txt` 同步更新。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_flag_validation_and_help_golden)'`，以及既有 `help_matches_ts_cli_golden`、`help_with_extensions_matches_ts_golden`（`tests/args.rs:931,947`）、`tests/cli_smoke.rs:139`。
- 通过：各退出码与错误码；`tests/golden/help.txt` 与 `tests/golden/help_with_extensions.txt` 更新后逐字节匹配；diff 仅新增/修改相关行；slug 规范化单测（大小写、空格、`..` 拒绝、超长截断、空）全覆盖，且规范化结果在分支名与目录名一致。

### WP24-AC22 脏工作区携带

- 场景：origin 有 1 个已跟踪修改 + 1 个未跟踪文件，When create，Then worktree 中同样有该修改与未跟踪文件；origin 的修改仍在、`git stash list` 不新增条目；模拟 apply 冲突时（先在 worktree 制造冲突）→ 删除 worktree 与 branch、exit 1、origin 完全不变。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_create_carries_dirty_state)'`。
- 通过：文件内容逐字节比对；origin `git status --porcelain` 与初始相同；冲突场景退出码 1、worktree 目录与 branch 均不存在、origin 文件 hash 不变。

### WP24-AC23 信任继承

- 场景：origin 未信任（trust store 无记录），When `--worktree` 启动准备，Then 新路径没有自动 trust 记录，`SettingsManagerCreateOptions.project_trusted==Some(false)`；origin 已信任时，入参为 `Some(true)`，且不写入新路径的 trust 记录。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_start_inherits_trust)'`。
- 通过：trust store 文件前后 hash 一致；`project_trusted` 断言等于 origin 决策；新 worktree 路径在 store 中不存在；未信任场景不加载 project 配置（沿用现有诊断）。

### WP24-AC24 resume×worktree 与退出保留

- 场景：`--resume <id> --worktree=feat` → exit 5，提示不支持组合，且不创建 worktree；正常 `--worktree` 会话退出后 worktree 与 branch 保留，sidecar 更新 `lastUsedAtMs`；再次 `--worktree=feat` 复用（`created:false`）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_rejects_resume_and_persists)'`。
- 通过：组合场景退出码 5 且 `worktrees/` 下无新增；退出后目录与 branch 存在；复用不复位；sidecar 中 `version` 不变且字段通过 schema 校验。

### WP24-AC25 `kiana worktree list/remove`

- 场景：两个 worktree（一干净一脏）；`worktree list --json` 列出 `path/branch/dirty/createdAtMs/ageMs/sessionId/orphan`；`remove clean` 成功；`remove dirty` exit 1 要求 `--force`；`remove dirty --force` 成功且默认保留 branch；`--delete-branch` 时删除 branch。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_list_and_remove)'`。
- 通过：JSON 字段与 dirty 判定断言；各退出码；`git worktree list` 中条目消失；branch 存在性断言；不存在的 name → exit 4。

### WP24-AC26 孤儿清扫 fail-closed

- 场景：3 个 worktree：A 超过 30 天且无 owner/隔离记录 → 删除；B 超过 30 天但对应会话 owner.lock 被活进程持有 → 跳过；C 有未释放的隔离 ownership 记录（retained）→ 跳过；`--dry-run` 只输出计划不删除；读锁失败或 sidecar 损坏时按 kept 处理。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(worktree_orphan_sweep_is_fail_closed)'`；复用 `isolation.rs:1577,1586,1693`。
- 通过：A 消失、B/C 存在；dry-run 前后目录 hash 一致；输出 JSON `{removed:[...], kept:[{path,reason}]}`，reason 为固定枚举（`live_session/retained/lock_unavailable/corrupt_metadata`）；任何不确定分支都不删除。

### WP24-AC27 drop-in 枚举与合并顺序

- 场景：Managed 目录含 base、`10-a.json`、`20-b.json`、`ignored.txt`、`.hidden.json`、子目录 `sub.json`、符号链接 `30-link.json`；When 装配会话配置，Then 生效顺序 base→10→20→30；后文件覆盖标量、对象深合并、ConcatDedup 数组去重；`ignored.txt`/隐藏文件/子目录被忽略；符号链接文件被接受；Enterprise 目录同样支持 `enterprise-settings.d`。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_dropins_merge_order_and_filters)'`；确定性输出与 golden `crates/kiana-config/tests/fixtures/managed_dropins_resolved.json` 逐字节比较（`kiana_json::stringify` + `include_str!` + `assert_eq!`；该 crate 无 `insta` dev-dependency，不新增依赖）。
- 通过：golden 一致；层数与 source 断言（每个文件一层，source 为 Managed/Enterprise）；diagnostics 为空；大小写排序按文件名字节序与 ClaudeCode 规则一致（ASCII 用例）。

### WP24-AC28 非法 drop-in 不阻断启动

- 场景：`15-bad.json` 语法错误、`16-schema.json` 类型非法；When 会话启动，Then 两文件被跳过且 `session_config_diagnostics` 含文件名，其余层照常生效，会话可启动；`kiana doctor --strict` exit 1 并列出两个文件，`kiana doctor`（无 `--strict`）exit 0 但打印诊断。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_dropins_invalid_json_is_diagnostic)'` + `cargo nextest run -p kiana-coding-agent -E 'test(doctor_reports_managed_diagnostics)'`。
- 通过：诊断数量与文件名精确匹配；resolve 结果等于移除坏文件后的结果；启动不失败（保持 `core_init.rs:190-193` 语义）；`--strict`/非 strict 退出码分别为 1/0；`kiana doctor --help` 已列出 `--strict`。

### WP24-AC29 优先级、策略与兼容

- 场景：(a) 无 drop-in 目录、无 MDM 时，resolve 结果与改动前录制的 golden 逐字节一致；(b) 同时有 Enterprise 与 Managed drop-ins 时，Enterprise 仍覆盖 Managed；(c) base 允许某工具、drop-in 拒绝同一工具 → deny 累积生效；allowlist 取最后处理的文件。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_settings_precedence_and_policy)'`，并跑 `cargo nextest run -p kiana-config` 全量确认无回归。
- 通过：(a) golden 一致；(b) 优先级断言；(c) `ManagedPolicy` 布尔、deny 集合、allowlist 断言；同优先级层按 append 顺序合并的断言；无新增 clippy warning。

### WP24-AC30 macOS MDM

- 场景：注入 fake probe：用户 plist 合法 → 生效且不读 HKLM/文件；用户 plist 缺失、设备 plist 合法 → 设备生效；两者缺失 → 文件 base+drop-ins 生效；plist 输出非 JSON/非对象 → 诊断并回退文件。真实 `plutil` 路径在 `#[cfg(target_os = "macos")]` 下用临时 plist 覆盖（当前 CI 无 macOS runner，未在 CI 跑时按平台跳过并记明）；注入超时参数验证 5000 ms 默认值。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_mdm_macos_first_source_wins)'`。
- 通过：来源标记断言（`MdmSourceKind::MacPlist(path)` 或 `None`）；调用计数断言（高优先级命中后不再探测低优先级）；诊断字段含路径与原因；回退后解析结果等于仅文件结果；非 macOS 平台该测试只跑 fake probe 分支。

### WP24-AC31 Windows MDM

- 场景：注入 fake registry：HKLM 有值 → 生效且忽略文件与 HKCU；HKLM 无值、base/drop-in 存在 → 文件生效且忽略 HKCU；都无、HKCU 有值 → HKCU 生效；`parse_reg_query` 支持 `REG_SZ`/`REG_EXPAND_SZ`、大小写不敏感、尾部空白裁剪。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_mdm_windows_first_source_wins)'` + `cargo nextest run -p kiana-config -E 'test(parse_reg_query_stdout)'`。
- 通过：三种优先级断言与调用计数；样例行解析断言；来源标记 `WindowsHklm`/`WindowsHkcu`；真实 `reg query` 测试标 `#[ignore]` 并在文档说明需 Windows 与管理员环境。

### WP24-AC32 Linux 无 MDM

- 场景：Linux 上探测返回 `None`，不产生子进程、不产生诊断；仅文件 base+drop-ins 生效。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_mdm_linux_is_noop)'`。
- 通过：probe 调用计数为 0 或返回 None；resolve 与仅文件路径结果一致；测试进程未 spawn `plutil`/`reg`；无警告输出。

### WP24-AC33 审计校验脚本

- 场景：合法 bundle → exit 0 且 `--json` 输出 `{ok:true,errors:[]}`；digest 篡改 → exit 1、`code:"digest_mismatch"`；payload 非 JSON → exit 1、`code:"payload_invalid"`；`bundleVersion:2` → exit 1、`code:"unsupported_version"`；缺字段 → 对应 code；脚本只 import 标准库。脚本自身退出码为 `0` 通过、`1` 校验失败、`2` 用法或 I/O 错误，与 kiana CLI 的 0-6 契约无关。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_audit_script_accepts_and_rejects)'`（测试内 `python3 scripts/check_work_audit.py --json <fixture>`，fixture 在 `crates/kiana-coding-agent/tests/fixtures/work_audit/`）。
- 通过：每个 fixture 的退出码与错误码精确匹配；`--json` 输出按键序稳定；脚本 import 列表只含 `argparse/hashlib/json/sys/pathlib` 等标准库（测试用静态文本断言）；对目录/不存在文件 → exit 2。

### WP24-AC34 CI 示例工作流

- 场景：`examples/ci/work-gate.yml` 存在；When 用文本断言检查，Then 含 `permissions: contents: read`、`git status --porcelain=v1 --untracked-files=normal --ignore-submodules=none`、`kiana work check .* --ci`、`python3 scripts/check_work_audit.py`；所有 `uses:` 均为 40 位 SHA；不含 `pull_request_target`；文件不在 `.github/workflows/` 下（避免每次 CI 真跑）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_gate_example_workflow_shape)'`（纯文本断言，不引入 YAML 依赖）。
- 通过：每条规则断言；示例中的失败步骤显式 `exit 1`；文档 `docs/implementation/kiana-v1/WORK-OPERATIONS.md` 链接该示例，且 `docs/START_HERE.md` 有链接到该文档。

### WP24-AC35 权限拒绝的失败路径

- 场景：`kiana work audit <id> --out <只读目录>/b.json` → exit 6，stderr 含目标路径与 OS 错误，目录内无半文件、无 `.tmp*` 残留、原目录清单与 hash 不变；Managed drop-in 中一个文件不可读（chmod 000，Unix）→ 该文件跳过且 `session_config_diagnostics` 含文件名与 `permission_denied`，其余层照常生效、会话仍启动；`kiana doctor --strict` exit 1 并列出该文件。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_audit_out_permission_denied)'`；`cargo nextest run -p kiana-config -E 'test(managed_dropins_unreadable_is_diagnostic)'`（Unix `#[cfg(unix)]`，Windows 跳过）。
- 通过：退出码 6/0/1 精确匹配；不存在半文件或临时文件；诊断文件名与错误码精确；resolve 结果等于移除该文件后的结果；账本与既有配置文件 hash 全程不变。

### WP24-AC36 MDM 探测超时

- 场景：注入永不返回的 fake probe；When 解析托管配置，Then 在超时（默认 5000 ms，测试注入 50 ms）内杀死并 `wait` 子进程、回退到文件来源、诊断 `probe_timeout`；不留下僵尸进程；常量默认值断言为 5000 ms。
- 验证：`cargo nextest run -p kiana-config -E 'test(managed_mdm_probe_timeout_falls_back)'`。
- 通过：子进程在 `timeout + 1s` 内被 kill 并回收（Unix 用 `try_wait`/进程表断言无残留）；解析结果等于仅文件的 golden；诊断含 `probe_timeout` 与来源；整个探测不超过上限且不 panic。

### WP24-AC37 kill -9 后恢复与陈旧租约

- 场景：子进程持有会话 S 的 `owner.lock` 后被 `SIGKILL`；When 运行 `kiana work list --session S`，Then exit 0（内核释放 flock），不误报 live；`owner.json` 中 pid 指向已不存在进程（或 pid 被复用但未持锁）→ 不视为 live；对应 worktree 的 sidecar owner 已死且超过注入的清扫阈值（测试把 30 天阈值注入为 0）→ `worktree sweep` 删除并在诊断标记 `stale_owner`。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_recovers_after_kill_nine)'`（Unix `#[cfg(unix)]`）。
- 通过：SIGKILL 后读命令 exit 0 且账本 hash 不变；活跃性判定以非阻塞 `flock` 结果为准（不靠 `owner.json` 的 pid 判活），陈旧 `owner.json` 不产生 exit 3；sweep 输出 `removed` 含该 worktree（`kept` 中不再出现），并且诊断标记 `stale_owner`；仍被活进程持有的会话/worktree 不删除。

### WP24-AC38 旧数据只读与回退

- 场景：state_dir 放 v1 `work_records` 与含旧 custom entry（`kiana.approval.*`、`kiana.work.verification`、`kiana.work.user_acceptance`）的 `main.jsonl`；依次运行 `list/show/check/audit`，Then 全部按 v1 语义读取；运行前后所有文件（相对路径集合、大小、mtime、sha256）完全一致，无新目录、无版本号变化；删除 worktree sidecar 后旧读取路径仍能启动（sidecar 可选）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(work_cli_legacy_is_read_only_and_sidecar_optional)'`。
- 通过：四条命令退出码符合各自场景；文件清单与 hash 全等；`kiana.work_records` 字节与 `main.jsonl` 字节不变；无迁移脚本运行痕迹；移除 sidecar 后 `list` 仍成功（exit 0）。

### WP 级 DoD

- 38 条 AC 全过，PR 内逐条贴验证命令与结果（或 golden/快照文件路径）。
- `cargo nextest run -p kiana-session -p kiana-config -p kiana-interactive -p kiana-coding-agent` 零失败；全量 `cargo nextest run --workspace --profile ci` 除已知时序 flake（重试两次确认）外零失败。
- `cargo clippy -p kiana-session -p kiana-config -p kiana-interactive -p kiana-coding-agent` 无新增 warning（与改动前基线 diff 为空）。
- 文档更新（缺一不可）：新增 `docs/implementation/kiana-v1/WORK-OPERATIONS.md`（CLI、退出码契约、审计信封 schema、worktree 生命周期、托管配置/MDM）；`docs/START_HERE.md` 阅读路线加一行；`ARCHITECTURE.md` §4 共享约定补审计信封/sidecar/退出码，§5 模块树补新文件；`docs/GLOSSARY.md` 补 Work Audit Bundle、Worktree Isolation、Managed Drop-in、MDM；`docs/COMMON_MISTAKES.md` 补“离线 check 不跑 tests_passed”“worktree 不继承额外信任”；CLI goldens `crates/kiana-coding-agent/tests/golden/help.txt`、`help_with_extensions.txt` 与 `kiana doctor --help` 文本。
- `cargo fmt --check` 通过；仓库内无 `cargo fmt` 造成的重排；`git diff --stat` 不触碰 `reference_project/`。
- 依赖零变更：`git diff -- Cargo.toml Cargo.lock` 为空，或仅新增 target-specific 引用已 pin 的 `windows-sys`（版本不变）并在 `ARCHITECTURE.md` 附录 A 登记。
- 新增代码无 `serde_json::to_string|to_vec|to_writer`（grep 断言）；所有 JSON 输出经过 `kiana-json`。
- 持久化只增不改：`kiana.work_records` v1、session JSONL 既有键与键序不变；新 sidecar 带 `version:1`；无迁移脚本。

## 任务切片

| 切片 | 目标 | 抄源（路径:行号） | Kiana 落点 | 覆盖 AC | 前置 |
|---|---|---|---|---|---|
| S1 只读 CLI 骨架（1.5 人日） | `kiana work list/show`、`--session/--all/--json`、退出码 0-6、非创建式会话探针、活会话保护、legacy/损坏跳过 | 自写（CLI 骨架/退出码/只读探针）；`crates/kiana-session/src/panel_commands.rs:579-599`；`reference_project/codex/codex-rs/worktree/src/metadata.rs:3,19,24`（版本化只读元数据） | `durable_store.rs`（新增 `session_dir_name`/`probe_session_access`/`SessionAccess`）、`work_store.rs`（新增 `list_all_session_headers`，返回 `WorkHeader`+skipped，因为 `list_all_sessions` 丢 header 状态）、`crates/kiana-coding-agent/src/work_cli.rs`（新）、`app.rs`（子命令分派）、`cli/args.rs`、`tests/work_cli.rs` | AC01-06,AC37 | WP14 会话持久化 |
| S2 `/work` 交互面板（1.5 人日） | 裸 `/work` 打开只读面板；列表/详情/空/错误/加载；generation guard 与取消；既有文本子命令不变 | `crates/kiana-interactive/src/interactive_mode/commands/tasks.rs:32,52,56,130`；`components/tasks_dialog.rs:371,599,636,665,692` | `crates/kiana-interactive/src/components/work_dialog.rs`（新）、`interactive_mode/commands/work.rs`（新）、`commands/panels.rs:16-27`（裸 `/work` 分流）、`tests/work_dialog.rs` | AC07-10 | WP12（审批/状态模型）、WP15（面板注册） |
| S3 离线验收与 `--ci`（1.5 人日） | `kiana work check`：文件族判定、tests_passed/空条件/workdir 未知 unverifiable、证据门、单行 CI 输出 | 自写（复用既有判定）；`crates/kiana-session/src/acceptance.rs:229-330,332-544,551-700,1774`；`subagent/verify.rs:137,147,159-208` | `crates/kiana-session/src/work_check.rs`（新，纯函数 + 报告结构；路径越界用共享 `resolve_scoped_path`（改为 `pub(crate)`）预先判定，不给已序列化的 `AcceptanceLeaf` 加字段）、`work_cli.rs`、`tests/work_check.rs`、`tests/fixtures` | AC11-14,AC38 | S1、WP12 |
| S4 审计导出（2 人日） | 确定性审计包构建器、有界转录扫描、原子写、跨入口一致 | 自写（信封/有界扫描/原子写）；`crates/kiana-session/src/subagent/result.rs:546,555`（sha256）；`reference_project/ClaudeCode/src/utils/settings/settings.ts:127-155`（presence 形态参考） | `crates/kiana-session/src/work_audit.rs`（新）、`panel_commands.rs`（`/work audit`）、`work_cli.rs`、`tests/work_audit.rs`、`tests/fixtures/work_audit_payload.golden` | AC15-19,AC35,AC38 | S1、S3 |
| S5 worktree 创建/携带/信任（2 人日） | `worktree create` 与 `--worktree[=<name>]`：分支、slug、sidecar、chdir、dirty carry、信任继承、resume 拒绝、持久保留 | `reference_project/qwen-code/.../gitWorktreeService.ts:34,37-38,2264-2306,3863`；`worktreeStartup.ts:138-250,288`；`reference_project/kilocode/.../WorktreeManager.ts:42,52`；`reference_project/codex/.../lib.rs:30,235-250` | `isolation.rs`（命名分支与 sidecar 读写）、`crates/kiana-coding-agent/src/worktree_cli.rs`（新）、`app.rs:323/345` 之后接入、`cli/args.rs`、`tests/worktree.rs`、`tests/worktree_cli.rs` | AC20-24 | S1、WP07（软）、WP14 |
| S6 worktree 生命周期与清扫（1.5 人日） | `worktree list/remove/sweep`；dirty 保护、branch 保留策略、孤儿 fail-closed、dry-run | `reference_project/qwen-code/packages/cli/src/serve/server/worktree-orphan-cleanup.ts:131,216-219,282,582`；`reference_project/codex/codex-rs/worktree/src/settings.rs:1-80` | `worktree_cli.rs`、`isolation.rs:1577,1586,1693`（keep/所有权复用） | AC25-26,AC37 | S5 |
| S7 托管 drop-ins（1 人日） | Managed/Enterprise 的 `*-settings.d/*.json`：枚举过滤、字典序、后写覆盖、坏文件诊断、doctor 可见、严格模式 | `reference_project/ClaudeCode/src/utils/settings/managedPath.ts:8-34`；`settings.ts:58-176` | `crates/kiana-config/src/settings/managed_files.rs`（新）、`layers.rs`（`managed_dropin_dir`）、`agent_session/setup.rs:48`、`doctor.rs`、`tests/managed_dropins.rs` | AC27-29,AC35 | WP01/WP03 配置分层 |
| S8 企业 MDM（1.5 人日） | macOS plist / Windows HKLM→文件→HKCU 的 first-source-wins、探测 trait、超时、诊断、Linux no-op | `reference_project/ClaudeCode/src/utils/settings/mdm/settings.ts:11-13,228-316`；`mdm/constants.ts:12,23,25,29,32,35,38,57,63,74`；`mdm/rawRead.ts:55-128` | `crates/kiana-config/src/settings/managed_mdm.rs`（新）、`managed_files.rs`、`setup.rs:48`、`doctor.rs`、`tests/managed_mdm.rs` | AC30-32,AC36 | S7、`windows-sys`（既有 pin） |
| S9 CI 校验器、示例与文档（1 人日） | `scripts/check_work_audit.py`、`examples/ci/work-gate.yml`、操作文档与全量文档链接、help goldens 收尾 | 自写（校验脚本/文档）；`reference_project/codex/.github/actions/check-clean-worktree/action.yml`；`reference_project/codex/.github/workflows/issue-translator.yml:17-50` | `scripts/check_work_audit.py`（新）、`examples/ci/work-gate.yml`（新）、`docs/implementation/kiana-v1/WORK-OPERATIONS.md`（新）、`README`/docs 链接 | AC33-34 + DoD | S1-S8 |

## 依赖与开放问题

### 依赖

| 依赖 | 关系 | 说明 |
|---|---|---|
| WP14 会话持久化与恢复 | 硬 | 复用会话目录命名、owner lease、`DurableWorkStore`；`--resume` × `--worktree` 拒绝依赖 resume 语义；CLI 只读访问必须与 owner 租约共存 |
| WP12 Work 多智能体与审批 | 硬 | approval/verification/user_acceptance JSONL 条目格式与“面板只读、审批归审批流”的边界；审计包必须覆盖 WP12 落下的全部条目 |
| WP15 命令与 TUI 基础设施 | 硬 | 裸 `/work` 分流、`PANEL_COMMANDS`、面板注册与 help；不得与 WP15 的命令表改动冲突 |
| WP01 / WP03 配置分层与诊断 | 硬 | drop-ins/MDM 必须接在唯一装配点 `load_session_config_layers` 上，并复用其诊断与跳层语义 |
| WP07 项目信任 | 软 | worktree 信任继承读 trust store 与 `SettingsManagerCreateOptions.project_trusted`；若 WP07 未落地，则退化为始终 `Some(false)` 并在文档标注 |
| WP21 控制面协议 | 软 | 本 WP 不加 RPC；库函数与退出码契约要能被后续 `work.list/show/audit` RPC 复用 |
| WP22 / WP23 桌面端 | 软 | 审计信封与 `--ci` 输出需可被桌面端/CI 直接消费，不依赖 human 文本解析 |

### 开放问题

1. **MDM 产品标识**：macOS 偏好域与 Windows 注册表键必须使用 Kiana 自己的稳定标识（本计划占位 `com.kiana.agent` 与 `HKLM\SOFTWARE\Policies\Kiana`）。发布后不可更改，需要产品确认后固化为常量并写入文档。
2. **`kiana work list` 缺省会话**：本计划沿用启动时的会话解析（`app.rs:1425`），解析不到则 exit 4 并提示 `--session/--all`；是否改为强制显式 `--session` 需确认。
3. **离线 check 的 workdir**：`WorkRequest.workdir` 为 `None` 时本计划要求 `--workdir` 覆盖，否则 unverifiable；是否把最终 workdir 持久化进账本（需要版本化迁移）另立任务。
4. **worktree 根目录**：本计划固定 `<continuity.state_dir>/worktrees` 并用 `KIANA_CONTINUITY_DIR` 覆盖；是否新增 `isolation.worktree_root` 配置项需确认。
5. **macOS 文件型 managed 目录**：本计划不迁移现有 `/etc/kiana`，只加 drop-in；是否要与 ClaudeCode 对齐到 `/Library/Application Support/Kiana` 需产品确认（涉及既有部署兼容）。
6. **Windows HKCU 语义**：本计划采用 ClaudeCode 的“无管理员策略且无文件时才读 HKCU”；企业场景是否允许用户级策略覆盖项目配置需安全评审。
7. **审计包内容边界**：当前只含证据 sha256/长度/截断标记，不含原文；8 MiB 转录上限与 8 KiB 证据上限是否满足合规审计需确认。
8. **退出码兼容**：0-6 是本 WP 新契约；现有 CLI 已在 `CliExit::new(0/1)` 之外使用 `2` 表示 auth `invalid_state`（`app.rs:1246,1299`、`auth_check.rs:294`），与本契约的“2 = 无法判定”冲突。需确认是把 auth invalid_state 改为 1，还是保留 2 并在 `WORK-OPERATIONS.md` 明确该例外；其余 3-6 当前未占用。
9. **worktree 保留策略**：本计划默认 30 天 + 手动 `sweep`，不引入 codex 的 keep-count；是否需要 `isolation.worktree_keep_count` 需确认。
10. **`/work` 面板是否长期只读**：若下一版要加 approve/accept 快捷操作，应并入 WP12 的审批交互设计，而不是在 WP24 追加。
11. **是否把 `work.list/show/audit` 纳入对外协议**：本计划只在 CLI 与库层提供；若 WP21 要加同名 RPC，需在 SPEC-V1.1-DELTA 中固化请求/响应与错误码映射。
